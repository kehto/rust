//! Source-bound request path and deferred delivery.

use crate::{
    ALL_CAPABILITIES, ApprovalFailure, Delivery, EnforceResult, PermissionRequirement,
    RateLimitMode, Runtime, RuntimePermissions, ServiceRegistry, SessionToken,
    authorization::policy_error,
    eligible_push, format_denial_reason, is_extension_domain, is_nap_request, is_nap_response,
    request_actions, resolve_capabilities_nap,
    results::{denial, fallback, field, unavailable},
    runtime::{relay_service, wire_domain},
    service::ServicePolicy,
    snapshot_approval_envelope,
    storage::handle_storage,
};
use serde_json::{Value, json};

/// Dispatch a validated message to an exact registered service. Callers using
/// this primitive directly must enforce identity, direction and permissions.
pub fn route_service_message(
    services: &mut ServiceRegistry,
    window_id: &str,
    message: &Value,
    send: &mut dyn FnMut(Value),
) -> bool {
    let Some((domain, _)) = field(message, "type").split_once('.') else {
        return false;
    };
    let Some(service) = services.get_mut(domain) else {
        return false;
    };
    service.handle_message(window_id, message, send);
    true
}

impl Runtime {
    /// Handle an envelope from a trusted host window lookup. For asynchronous
    /// transports prefer [`Self::handle_bound_message`] with the original token.
    pub fn handle_message(&mut self, window_id: &str, message: &Value) -> Vec<Delivery> {
        let Some(token) = self.sessions.token(window_id) else {
            return vec![];
        };
        self.handle_bound_message(&token, message)
    }

    /// Reject stale transport tokens before any service call, prompt or reply.
    /// Returned deliveries form an ordered, in-memory queue for the host.
    pub fn handle_bound_message(&mut self, token: &SessionToken, message: &Value) -> Vec<Delivery> {
        self.try_handle_bound_message(token, message)
            .unwrap_or_default()
    }

    /// Like [`Self::handle_bound_message`], but distinguishes an unavailable
    /// policy lock from a completed one-way operation. On [`ApprovalFailure::Busy`]
    /// nothing has been dispatched. Retain the original token and retry in
    /// order. An empty success includes stale tokens and must never be retried.
    pub fn try_handle_bound_message(
        &mut self,
        token: &SessionToken,
        message: &Value,
    ) -> Result<Vec<Delivery>, ApprovalFailure> {
        self.apply_invalidations()?;
        if !self.session_status(token)? {
            return Ok(vec![]);
        }
        let kind = field(message, "type");
        let Some((domain, action)) = kind.split_once('.') else {
            return Ok(vec![]);
        };
        let id = token.window_id();
        if action.is_empty() || !self.exposes(id, domain) {
            return Ok(vec![]);
        }
        let mut responses = Vec::new();
        if request_actions(domain).is_some() {
            if !is_nap_request(kind) {
                if let Some(warning) = self.ignored.report(domain, kind) {
                    (self.warn)(&warning);
                }
                return Ok(vec![]);
            }
            // NAP-INC 005a70f authorizes both peers at open. Membership
            // alone routes traffic and cleanup on that live channel. A
            // legacy budget must never silently discard the terminal close.
            if matches!(
                kind,
                "inc.channel.emit" | "inc.channel.broadcast" | "inc.channel.close"
            ) {
                self.dispatch(id, domain, message, &mut responses);
                return Ok(self.drain_deliveries());
            }
            if domain != "link"
                && let Some(policy) = &self.permissions
                && !policy
                    .try_lock()
                    .map_err(policy_error)?
                    .has_interface(id, domain)
            {
                return Ok(vec![]);
            }
            let sender_cap = resolve_capabilities_nap(kind).sender_cap;
            if let Some(cap) = sender_cap
                && !self.enforce(id, cap)
            {
                responses.extend(denial(message, &format_denial_reason(cap)));
            } else if let Some(reason) = self.charge(id, domain, kind) {
                responses.extend(denial(message, reason));
            } else if let Some(reason) = self.legacy_denial(id, message, sender_cap) {
                responses.extend(denial(message, &reason));
            } else {
                self.dispatch(id, domain, message, &mut responses);
            }
        } else if is_extension_domain(domain) {
            self.extension(id, domain, message, &mut responses);
        }
        self.outgoing.extend(
            responses
                .into_iter()
                .filter(|response| valid_response(domain, response))
                .map(|msg| self.leases.issue(token, msg)),
        );
        Ok(self.drain_deliveries())
    }

    fn enforce(&mut self, id: &str, capability: &str) -> bool {
        self.sessions
            .get_entry_by_window_id(id)
            .is_some_and(|entry| {
                let identity = entry.identity();
                let allowed = self.acl.check(&identity, capability);
                if let Some(audit) = &mut self.audit {
                    audit(&identity, &EnforceResult::new(allowed, capability));
                }
                allowed
            })
    }

    fn charge(&self, id: &str, domain: &str, kind: &str) -> Option<&'static str> {
        let policy = self.permissions.as_ref()?;
        if !matches!(domain, "storage" | "inc" | "config")
            || matches!(kind, "inc.unsubscribe" | "config.unsubscribe")
        {
            return None;
        }
        // NAP-INC requires a real list and NAP-CONFIG specifies no budget
        // failure result for snapshots/registrations. Observe those calls.
        let mode = if matches!(
            kind,
            "inc.channel.list" | "config.get" | "config.subscribe" | "config.registerSchema"
        ) {
            RateLimitMode::Observe
        } else {
            RateLimitMode::Enforce
        };
        let decision = policy
            .try_lock()
            .ok()
            .map_or(Err(ApprovalFailure::Unavailable), |mut manager| {
                manager.charge(id, kind, mode)
            });
        match decision {
            Ok(()) => None,
            Err(ApprovalFailure::Busy) => Some("rate limit exceeded"),
            Err(_) => Some("permission budget unavailable"),
        }
    }

    fn extension(&mut self, id: &str, domain: &str, message: &Value, responses: &mut Vec<Value>) {
        let kind = field(message, "type");
        let Some(handler) = self.services.get(domain) else {
            return;
        };
        let policies = handler.message_capabilities();
        let Some(cap) = policies.get(kind) else {
            return;
        };
        if let Some(cap) = cap
            && (!ALL_CAPABILITIES.contains(&cap.as_str()) || !self.enforce(id, cap))
        {
            return;
        }
        if self.legacy_denial(id, message, cap.as_deref()).is_some() {
            return;
        }
        if let Some(policy) = &self.permissions {
            if snapshot_approval_envelope(message).is_none() {
                return;
            }
            if let Some(raw) = message.get("id") {
                let Some(key) = raw
                    .as_str()
                    .filter(|key| !key.is_empty() && key.encode_utf16().count() <= 256)
                else {
                    return;
                };
                let seen = self.seen.entry(id.into()).or_default();
                if seen.len() >= 4096 || !seen.insert((kind.into(), key.into())) {
                    return;
                }
            }
            if let Err(failure) = RuntimePermissions::authorize_shared(
                policy,
                id,
                kind,
                &[PermissionRequirement::interface(domain)],
            ) && let Some(handler) = self.services.get_mut(domain)
            {
                handler.on_permission_denied(id, message, failure.as_str(), &mut |v| {
                    responses.push(v)
                });
                return;
            }
        }
        route_service_message(&mut self.services, id, message, &mut |v| responses.push(v));
    }

    fn dispatch(&mut self, id: &str, domain: &str, message: &Value, responses: &mut Vec<Value>) {
        match domain {
            "count" => responses.extend(self.counts.dispatch(
                id,
                message,
                self.services.get_mut("count").map(Box::as_mut),
            )),
            "storage" => responses.extend(handle_storage(
                id,
                message,
                &self.sessions,
                &self.acl,
                self.storage.as_mut(),
                Some(&self.persistence_events),
            )),
            "inc" => {
                let (acl, sessions, permissions) = (&self.acl, &self.sessions, &self.permissions);
                let eligible = |target: &str, cap: &str| {
                    sessions
                        .get_entry_by_window_id(target)
                        .is_some_and(|entry| {
                            entry.allows_domain("inc")
                                && acl.check(&entry.identity(), cap)
                                && permissions
                                    .as_ref()
                                    .is_none_or(|policy| policy.has_interface(target, "inc"))
                        })
                };
                let routes = self.inc.handle_message(id, message, sessions, &eligible);
                self.queue(routes);
            }
            "relay" => self.relay.handle_message_with_permissions(
                id,
                message,
                relay_service(&mut self.services),
                self.permissions.as_deref(),
                &mut |response| responses.push(response),
            ),
            _ => {
                if message["type"] == "keys.forward"
                    && let Some(hotkeys) = &mut self.hotkeys
                {
                    // NAP-KEYS #9 carries wire modifiers. Project just the
                    // six keyboard fields into the host's hotkey convention.
                    hotkeys(
                        id,
                        &json!({
                            "key": field(message, "key"),
                            "code": field(message, "code"),
                            "ctrlKey": message["ctrl"] == true,
                            "altKey": message["alt"] == true,
                            "shiftKey": message["shift"] == true,
                            "metaKey": message["meta"] == true,
                        }),
                    );
                    return;
                }
                if route_service_message(&mut self.services, id, message, &mut |v| {
                    responses.push(v)
                }) {
                    return;
                }
                if let Some(mut response) = fallback(message) {
                    if domain == "identity"
                        && let Some(provider) = &mut self.identity
                    {
                        match field(message, "type") {
                            "identity.getPublicKey" => {
                                response["pubkey"] = Value::String(provider(id).0)
                            }
                            "identity.getRelays" => response["relays"] = provider(id).1,
                            _ => {}
                        }
                    }
                    responses.push(response);
                } else if domain != "notify" {
                    if self.unrouted.insert(domain.into()) {
                        (self.warn)(&format!(
                            "[KEHTO_UNROUTED_SERVICE_DOMAIN] Register the {domain} service before exposing it. Warned once per domain per runtime."
                        ));
                    }
                    if self
                        .sessions
                        .get_entry_by_window_id(id)
                        .is_some_and(|entry| entry.domains.is_some())
                    {
                        responses.extend(unavailable(message));
                    }
                }
            }
        }
    }

    /// Deliver a host push only after current source, grant and recipient checks.
    pub fn send_to_eligible_napplet(&self, window_id: &str, message: &Value) -> Option<Delivery> {
        let kind = field(message, "type");
        let (domain, _) = kind.split_once('.')?;
        if !self.can_access(window_id, domain) {
            return None;
        }
        self.eligible_push_for(window_id, domain, message)
    }

    fn eligible_push_for(
        &self,
        window_id: &str,
        domain: &str,
        message: &Value,
    ) -> Option<Delivery> {
        let kind = field(message, "type");
        let entry = self.sessions.get_entry_by_window_id(window_id)?;
        let policies = self
            .services
            .get(domain)
            .map(|service| service.push_capabilities())
            .unwrap_or_default();
        let token = self.sessions.token(window_id)?;
        eligible_push(kind, &self.capabilities(&entry.identity()), &policies)
            .then(|| self.leases.issue(&token, message.clone()))
    }

    /// Insert a host event into the local relay ring and deliver matching subscriptions.
    pub fn inject_event(&mut self, topic: &str, payload: &Value) -> Vec<Delivery> {
        let deliveries = self.relay.inject_event(topic, payload.clone());
        self.queue_relay(deliveries);
        self.drain_deliveries()
    }

    fn relay_eligible(&self, window: &str, message: &Value) -> bool {
        let cap = if matches!(
            field(message, "type"),
            "relay.publish.result" | "relay.publishEncrypted.result" | "relay.publish.error"
        ) {
            "relay:write"
        } else {
            "relay:read"
        };
        self.exposes(window, "relay")
            && self
                .sessions
                .get_entry_by_window_id(window)
                .is_some_and(|entry| self.acl.check(&entry.identity(), cap))
    }

    fn queue_relay(&mut self, deliveries: Vec<(String, Value)>) {
        for (window, message) in deliveries {
            if self.relay_eligible(&window, &message)
                && let Some(token) = self.sessions.token(&window)
            {
                self.outgoing
                    .push(self.leases.issue(&token, message).deferred());
            }
        }
    }

    /// Collect authorized deferred replies, service pushes and relay deliveries.
    pub fn drain_deliveries(&mut self) -> Vec<Delivery> {
        if let Some(gate) = &mut self.legacy {
            gate.flush();
        }
        if self.apply_invalidations().is_err() {
            return Vec::new();
        }
        let mut queued = Vec::new();
        for (name, handler) in &mut self.services {
            if !self.contexts.contains_key(name) {
                continue;
            }
            let domain = wire_domain(name);
            handler.drain_messages(&mut |window, message| {
                if let Some(token) = self.sessions.token(window) {
                    queued.push((domain.to_owned(), token, message, false));
                }
            });
        }
        // A worker may have completed a request via its original endpoint
        // during drain_messages. Include that reply in this turn.
        for (name, context) in &self.contexts {
            for (token, message) in context.drain() {
                queued.push((wire_domain(name).to_owned(), token, message, true));
            }
        }
        for (domain, token, message, validated) in queued {
            let id = token.window_id();
            if !self.sessions.is_current(&token) || !self.exposes(id, &domain) {
                continue;
            }
            if domain == "relay" {
                // Only the relay adapter can consume the retained service error.
                // It projects the error onto a canonical publish result.
                if (valid_response(&domain, &message) || message["type"] == "relay.publish.error")
                    && self.relay_eligible(id, &message)
                {
                    self.relay
                        .receive(id, &message, relay_service(&mut self.services), &mut |v| {
                            self.outgoing.push(self.leases.issue(&token, v).deferred())
                        });
                }
            } else if !valid_response(&domain, &message) {
                continue;
            } else if domain == "count" {
                if let Some(result) = self.counts.receive(id, &message) {
                    self.outgoing
                        .push(self.leases.issue(&token, result).deferred());
                }
            } else if validated {
                self.outgoing
                    .push(self.leases.issue(&token, message).deferred());
            } else if let Some(delivery) = self.eligible_push_for(id, &domain, &message) {
                self.outgoing.push(delivery.deferred());
            }
        }
        let relay = self.relay.poll_with_permissions(
            relay_service(&mut self.services),
            self.permissions.as_deref(),
        );
        self.queue_relay(relay);
        self.release_outgoing()
    }

    /// Drive queued deliveries from a native event loop.
    pub fn poll(&mut self) -> Vec<Delivery> {
        self.drain_deliveries()
    }
}

fn valid_response(domain: &str, message: &Value) -> bool {
    let kind = field(message, "type");
    kind.split_once('.').is_some_and(|(name, action)| {
        name == domain
            && !action.is_empty()
            && (is_extension_domain(domain) || is_nap_response(kind))
    })
}
