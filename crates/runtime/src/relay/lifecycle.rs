use std::sync::Mutex;

use crate::RuntimePermissions;
use serde_json::{Value, json};

use super::buffer::{Key, key};
use super::failure::service_call;
use super::handler::{RelayHandler, RelayService, text};
use super::plan::CANCELLED;

impl RelayHandler {
    /// Handle a deferred service delivery after the caller has checked its endpoint.
    ///
    /// Services discard queued output when replacing a subscription. Captured pool
    /// callbacks instead use a private channel per registration and [`Self::poll`].
    pub fn receive(
        &mut self,
        window_id: &str,
        response: &Value,
        service: RelayService<'_>,
        send: &mut dyn FnMut(Value),
    ) {
        if matches!(
            text(response, "type"),
            "relay.publish.result" | "relay.publish.error"
        ) {
            self.publish_response(&key(window_id, text(response, "id")), response, send);
            return;
        }
        let target = key(window_id, text(response, "subId"));
        if self.reads.get(&target).is_some_and(|reader| reader.service)
            && self.service_delivery(&target, response, send)
        {
            self.close_read(&target, service);
        }
    }

    pub(super) fn close_read(&mut self, target: &Key, service: RelayService<'_>) {
        if let Some(reader) = self.reads.remove(target) {
            reader.signal.cancel();
            self.buffer.close(&target.0, &target.1);
            if let Some(service) = service.filter(|_| reader.service) {
                let close = json!({"type":"relay.close","subId":target.1,"id":target.1});
                let _ =
                    service_call(|| service.handle_message(&target.0, &close, &mut std::mem::drop));
            }
        }
    }

    /// Check asynchronous pool deliveries, authorization changes and EOSE deadlines.
    ///
    /// Call on the host's event loop and recheck each destination against live
    /// source/domain/ACL policy before forwarding the returned envelope.
    pub fn poll(&mut self, service: RelayService<'_>) -> Vec<(String, Value)> {
        self.poll_with_permissions(service, None)
    }

    /// Drive deferred planners and deliveries with the same authority as dispatch.
    /// If that authority is missing, a pending scoped operation fails closed.
    pub fn poll_with_permissions(
        &mut self,
        mut service: RelayService<'_>,
        permissions: Option<&Mutex<RuntimePermissions>>,
    ) -> Vec<(String, Value)> {
        let now = (self.options.now)();
        let mut outgoing: Vec<_> = self
            .outbox
            .drain(..)
            .filter(|(_, signal, _)| !signal.aborted())
            .map(|(window, _, message)| (window, message))
            .collect();
        self.poll_plans(service.as_deref_mut(), permissions, now, &mut outgoing);
        let reads: Vec<_> = self.reads.keys().cloned().collect();
        for target in reads {
            let mut send = |response| outgoing.push((target.0.clone(), response));
            let finished = self.drain_pool(&target, &mut send)
                || (self.reads[&target].expired(now) && self.end_read(&target, &mut send));
            if finished {
                self.close_read(&target, service.as_deref_mut());
            }
        }
        let expired: Vec<_> = self
            .publishes
            .iter()
            .filter(|(_, p)| p.signal.aborted() || p.deadline <= now)
            .map(|(target, _)| target.clone())
            .collect();
        for target in expired {
            self.expire_publish(&target, &mut |response| {
                outgoing.push((target.0.clone(), response))
            });
        }
        outgoing
    }

    /// Revoke all pending reads and plans. Each live stream receives a single
    /// terminal message. Queries fail without returning partially collected data.
    pub fn revoke_relay_subscriptions(
        &mut self,
        window_id: &str,
        mut service: RelayService<'_>,
    ) -> Vec<Value> {
        let mut replies = Vec::new();
        for (window, operation, id) in self.cancel_plans(window_id, false) {
            if operation == "query" {
                replies.push(json!({"type":"relay.query.result","id":id,"error":CANCELLED}));
            } else if !self.reads.contains_key(&(window, id.clone())) {
                // A pending replacement can share a subId with a live stream.
                replies
                    .push(json!({"type":"relay.closed","subId":id,"reason":"denied: relay:read"}));
            }
        }
        let mut revoked = Vec::new();
        // Invalidate all callbacks before invoking any external cleanup.
        for (target, reader) in self.reads.iter().filter(|(k, _)| k.0 == window_id) {
            reader.signal.cancel();
            let reason = if reader.query_id().is_some() {
                CANCELLED
            } else {
                "denied: relay:read"
            };
            revoked.push((target.clone(), reader.error(&target.1, reason)));
        }
        for (target, message) in revoked {
            self.close_read(&target, service.as_deref_mut());
            replies.push(message);
        }
        replies
    }

    /// Revoke write access without interrupting unrelated subscriptions.
    ///
    /// Planning and pending publication acknowledgements each get one failure.
    /// A signed event already accepted by an external relay cannot be recalled.
    pub fn revoke_relay_publishes(&mut self, window_id: &str) -> Vec<Value> {
        let mut replies = Vec::new();
        let mut deny = |kind: &str, id: &str| {
            replies.push(json!({"type":kind,"id":id,"ok":false,"error":"denied: relay:write"}));
        };
        for (_, operation, id) in self.cancel_plans(window_id, true) {
            deny(&format!("relay.{operation}.result"), &id);
        }
        for ((window, id), publish) in &self.publishes {
            if window == window_id {
                deny(publish.result_type(), id);
            }
        }
        self.cancel_publishes(|window| window == window_id);
        replies
    }

    /// Detach the registered service without forgetting committed event IDs,
    /// buffered events or subscriptions owned by the independent relay pool.
    pub fn reset_service(&mut self) {
        self.pending.clear();
        self.deferred.clear();
        let attached: Vec<_> = self
            .reads
            .iter()
            .filter(|(_, r)| r.service)
            .map(|(key, _)| key.clone())
            .collect();
        for key in attached {
            self.close_read(&key, None);
        }
        // An adapter publication settles synchronously. Only service-owned
        // publications can remain pending when a service is detached.
        self.cancel_publishes(|_| true);
    }

    /// Retire the document and its in-flight work without delivering to a replacement.
    /// The runtime also calls the registered service's window teardown hook.
    pub fn destroy_window(&mut self, window_id: &str) {
        self.revoke_relay_subscriptions(window_id, None);
        self.cancel_plans(window_id, true);
        self.pubkeys.remove(window_id);
        self.outbox.retain(|(window, _, _)| window != window_id);
        self.cancel_publishes(|window| window == window_id);
    }

    fn cancel_publishes(&mut self, matches: impl Fn(&str) -> bool) {
        let pending: Vec<_> = self
            .publishes
            .keys()
            .filter(|(window, _)| matches(window))
            .cloned()
            .collect();
        for target in pending {
            self.publishes[&target].signal.cancel();
            self.expire_publish(&target, &mut std::mem::drop);
        }
    }
}
