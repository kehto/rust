//! NIP-65 discovery and signing for NAP-OUTBOX #32 at 8865f73.

use indexmap::{IndexMap, IndexSet};
use kehto_nip::NostrEvent;
use kehto_runtime::ApprovalSignal;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};

use super::{
    OUTBOX_RELAY_ORIGIN_BUDGET, default_relay_allowed, outbox_types::*, parse_relay_url,
    readers::OutboxReader, select_read_relays,
};

pub(super) const UNAVAILABLE: &str = "relay list unavailable";
pub(super) const POLICY_DENIED: &str = "policy denied";
pub(super) const TIMEOUT: &str = "relay timeout";
pub(super) const PUBLISH_DENIED: &str = "publish denied";

/// Inject a host relay transport, NIP-65 index and optional signer.
pub struct RelayPoolOutboxRouterOptions {
    /// Relay transport. The host checks DNS and addresses before opening each socket.
    pub relay_pool: Box<dyn OutboxRelayPool>,
    /// Read a host-owned index. Return promptly, with missing entries for unknown authors.
    pub load_relay_lists: RelayListLoader,
    /// Optional deferred NIP-65 index for queries and subscriptions. Return
    /// promptly and send one result. Publishing and diagnostic resolution
    /// consult the synchronous index. Keep it current when lookups finish.
    pub load_relay_lists_async: Option<RelayListLoaderAsync>,
    /// Notify the host to poll when a transport or metadata task becomes ready.
    pub on_deliveries_pending: Option<kehto_runtime::DeliveryWaker>,
    /// Host-configured relays for missing lists. Never replace a required inbox.
    pub fallback_relays: Vec<String>,
    /// Sign a template exactly once. Omission disables publishing.
    pub sign_event: Option<OutboxSigner>,
    /// Identify the signer before requesting permission for the chosen URLs.
    pub get_signer_pubkey: Option<Box<dyn FnMut() -> Result<String, String> + Send>>,
    /// Verify ID and signature before delivery. Only replace with an equivalent verifier.
    pub verify_event: OutboxVerifier,
    /// Further selection policy. Invalid or credential-bearing URLs always fail.
    pub is_relay_allowed: Option<OutboxRelayPolicy>,
    /// Origin budget for read plans. Set this to the host's maximum requirements less one.
    pub max_relay_origins: usize,
    /// Overall query deadline. Defaults to 4000 ms.
    pub default_timeout_ms: u64,
}

impl RelayPoolOutboxRouterOptions {
    /// Construct a read-only router configuration with NIP-01 verification enabled.
    pub fn new(
        relay_pool: impl OutboxRelayPool + 'static,
        load_relay_lists: impl FnMut(&[String]) -> Result<BTreeMap<String, RelayListEntry>, String>
        + Send
        + 'static,
        fallback_relays: Vec<String>,
    ) -> Self {
        Self {
            relay_pool: Box::new(relay_pool),
            load_relay_lists: Box::new(load_relay_lists),
            load_relay_lists_async: None,
            on_deliveries_pending: None,
            fallback_relays,
            sign_event: None,
            get_signer_pubkey: None,
            verify_event: Arc::new(|event| {
                serde_json::from_value::<NostrEvent>(event.clone()).is_ok_and(|e| e.verify())
            }),
            is_relay_allowed: None,
            max_relay_origins: OUTBOX_RELAY_ORIGIN_BUDGET,
            default_timeout_ms: 4_000,
        }
    }

    pub(super) fn allowed(&self, url: &str) -> bool {
        match self.is_relay_allowed.as_ref() {
            Some(policy) => parse_relay_url(url).is_some() && policy(url),
            None => default_relay_allowed(url, &self.fallback_relays),
        }
    }
}

/// Concrete [`OutboxRouter`] with independent planning and execution.
pub struct RelayPoolOutboxRouter(pub(super) Arc<Mutex<RelayPoolOutboxRouterOptions>>);
impl RelayPoolOutboxRouter {
    pub(super) fn host(&self) -> MutexGuard<'_, RelayPoolOutboxRouterOptions> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Create a router with a host-supplied NIP-65 index.
///
/// ```
/// use kehto_services::{OutboxRelayPool, RelayPoolOutboxRouter, RelayPoolOutboxRouterOptions,
///     create_relay_pool_outbox_router};
/// fn build(pool: impl OutboxRelayPool + 'static) -> RelayPoolOutboxRouter {
///     let options = RelayPoolOutboxRouterOptions::new(
///         pool, |_| Ok(Default::default()), vec!["wss://fallback.example".into()]);
///     create_relay_pool_outbox_router(options)
/// }
/// ```
pub fn create_relay_pool_outbox_router(
    options: RelayPoolOutboxRouterOptions,
) -> RelayPoolOutboxRouter {
    RelayPoolOutboxRouter(Arc::new(Mutex::new(options)))
}

pub(super) fn authors(filters: &[Value], hints: &[String]) -> Vec<String> {
    filters
        .iter()
        .filter_map(|f| f["authors"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .chain(hints.iter().map(String::as_str))
        .collect::<IndexSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

impl RelayPoolOutboxRouterOptions {
    pub(super) fn lookup(&mut self, keys: &[String]) -> BTreeMap<String, RelayListEntry> {
        if keys.is_empty() {
            return BTreeMap::new();
        }
        // Discovery failure is missing data, never a policy decision.
        (self.load_relay_lists)(keys).unwrap_or_default()
    }

    fn discover(
        &mut self,
        keys: &[String],
        direction: OutboxDirection,
        hints: &[String],
    ) -> OutboxRelayPlan {
        let lists = self.lookup(keys);
        self.resolve(&lists, keys, direction, hints)
    }

    pub(super) fn resolve(
        &self,
        lists: &BTreeMap<String, RelayListEntry>,
        keys: &[String],
        direction: OutboxDirection,
        hints: &[String],
    ) -> OutboxRelayPlan {
        let mut candidates = IndexMap::<String, IndexSet<String>>::new();
        let mut plan = OutboxRelayPlan::default();
        for key in keys {
            let urls = lists.get(key).map(|entry| match direction {
                OutboxDirection::Read => &entry.write,
                OutboxDirection::Write => &entry.read,
            });
            let Some(urls) = urls.filter(|urls| !urls.is_empty()) else {
                plan.missing_authors.push(key.clone());
                continue;
            };
            for url in urls {
                // Keep malformed URLs as lost-author evidence for the budget calculation.
                if parse_relay_url(url).is_none() || self.allowed(url) {
                    candidates
                        .entry(url.clone())
                        .or_default()
                        .insert(key.clone());
                }
            }
        }
        let has_authors = candidates.keys().any(|url| parse_relay_url(url).is_some());
        if has_authors {
            plan.source = OutboxRelaySource::Nip65;
        } else {
            candidates.clear();
            for url in self.fallback_relays.iter().filter(|url| self.allowed(url)) {
                candidates.insert(url.clone(), IndexSet::new());
                plan.routing
                    .insert(url.clone(), (OutboxRelayOrigin::Fallback, keys.to_owned()));
            }
            if !candidates.is_empty() {
                plan.source = OutboxRelaySource::Fallback;
            }
        }
        for url in hints.iter().filter(|url| self.allowed(url)) {
            candidates.entry(url.clone()).or_default();
            plan.routing
                .insert(url.clone(), (OutboxRelayOrigin::Hint, keys.to_owned()));
        }
        let selected = select_read_relays(&candidates, self.max_relay_origins);
        plan.relays = selected.relays;
        plan.partial = selected.partial;
        if plan.relays.is_empty() {
            plan.source = OutboxRelaySource::Fallback;
        }
        for url in &plan.relays {
            plan.routing.entry(url.clone()).or_insert_with(|| {
                (
                    OutboxRelayOrigin::Nip65,
                    candidates[url].iter().cloned().collect(),
                )
            });
        }
        plan
    }

    fn publish_targets(
        &mut self,
        key: &str,
        options: &OutboxPublishOptions,
        allow_fallback: bool,
    ) -> Result<OutboxRelayPlan, String> {
        let mut targets = IndexSet::new();
        if options.to_outbox {
            let lists = self.lookup(&[key.to_owned()]);
            let urls = lists
                .get(key)
                .map(|entry| &entry.write)
                .filter(|urls| !urls.is_empty());
            if let Some(urls) = urls {
                self.require(urls, &mut targets)?;
            } else if allow_fallback {
                targets.extend(
                    self.fallback_relays
                        .iter()
                        .filter(|url| self.allowed(url))
                        .cloned(),
                );
            }
            if targets.is_empty() {
                return Err(UNAVAILABLE.into());
            }
        }
        let recipients = authors(&[], &options.to_inboxes);
        let inboxes = self.lookup(&recipients);
        for recipient in &recipients {
            let inbox = inboxes.get(recipient).ok_or(UNAVAILABLE)?;
            self.require(&inbox.read, &mut targets)?;
        }
        let required_relays = targets.iter().cloned().collect();
        targets.extend(
            options
                .relays
                .iter()
                .filter(|url| self.allowed(url))
                .cloned(),
        );
        Ok(OutboxRelayPlan {
            relays: targets.into_iter().collect(),
            required_relays,
            author: Some(key.into()),
            ..Default::default()
        })
    }

    fn require(&self, urls: &[String], targets: &mut IndexSet<String>) -> Result<(), String> {
        if urls.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        let mut allowed = urls.iter().filter(|url| self.allowed(url)).peekable();
        if allowed.peek().is_none() {
            return Err(POLICY_DENIED.into());
        }
        targets.extend(allowed.cloned());
        Ok(())
    }

    fn sign(&mut self, template: &Value) -> Result<Value, String> {
        let signer = self.sign_event.as_mut().ok_or(PUBLISH_DENIED)?;
        let signed = signer(template)?;
        if !signed["pubkey"].is_string()
            || !signed["id"].is_string()
            || !(self.verify_event)(&signed)
        {
            return Err(PUBLISH_DENIED.into());
        }
        Ok(signed)
    }

    fn dispatch(&mut self, event: Value, plan: &OutboxRelayPlan) -> OutboxPublishResult {
        let mut result = OutboxPublishResult {
            event_id: event["id"].as_str().map(str::to_owned),
            event: Some(event.clone()),
            ..Default::default()
        };
        if plan
            .author
            .as_deref()
            .is_some_and(|key| event["pubkey"] != key)
        {
            result.error = Some("signing identity changed".into());
            return result;
        }
        let statuses = match self.relay_pool.publish(&event, &plan.relays) {
            Ok(statuses) => statuses,
            Err(error) => {
                result.error = Some(publish_failure(&error).into());
                return result;
            }
        };
        for url in &plan.relays {
            let accepted = statuses.as_ref().is_none_or(|s| s.get(url) == Some(&true));
            result.relays.insert(url.clone(), accepted);
        }
        result.ok = if plan.required_relays.is_empty() {
            result.relays.values().any(|v| *v)
        } else {
            plan.required_relays
                .iter()
                .all(|url| result.relays.get(url) == Some(&true))
        };
        if !result.ok {
            result.error = Some(TIMEOUT.into());
        }
        result
    }
}

// NAP-OUTBOX's open list of errors has no relay-refused reason. As in the
// web service, failure to accept a publish is a timeout, never a denial.
pub(super) fn publish_failure(reason: &str) -> &'static str {
    match reason {
        PUBLISH_DENIED => PUBLISH_DENIED,
        UNAVAILABLE => UNAVAILABLE,
        _ => TIMEOUT,
    }
}

impl OutboxRouter for RelayPoolOutboxRouter {
    fn set_delivery_waker(&mut self, wake: Option<kehto_runtime::DeliveryWaker>) {
        self.host().on_deliveries_pending = wake;
    }
    fn resolve_relays(&mut self, target: &OutboxTarget) -> Result<OutboxRelayPlan, String> {
        let keys = if target.authors.is_empty() {
            target.pubkey.iter().cloned().collect()
        } else {
            authors(&[], &target.authors)
        };
        Ok(self.host().discover(&keys, target.direction, &[]))
    }

    fn plan_read(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Result<OutboxRelayPlan, String> {
        Ok(self.host().discover(
            &authors(filters, &options.authors),
            OutboxDirection::Read,
            &options.relays,
        ))
    }

    fn plan_read_async(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Option<OutboxReadPlanPoller> {
        let mut pending = self.begin_discovery(&authors(filters, &options.authors), options)?;
        Some(Box::new(move || pending.poll()))
    }

    fn query_stream(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Result<Box<dyn OutboxQueryStream>, String> {
        Ok(Box::new(self.direct(filters, options, false)))
    }

    fn subscribe(
        &mut self,
        filters: &[Value],
        options: &OutboxSubscribeOptions,
    ) -> Result<Box<dyn OutboxRouterSubscription>, String> {
        Ok(Box::new(self.direct(filters, options, true)))
    }

    fn query_with_plan(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxQueryStream>, String> {
        Ok(Box::new(OutboxReader::open(
            &mut self.host(),
            filters,
            options,
            plan,
            signal,
        )))
    }

    fn subscribe_with_plan(
        &mut self,
        filters: &[Value],
        options: &OutboxSubscribeOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxRouterSubscription>, String> {
        Ok(Box::new(OutboxReader::open(
            &mut self.host(),
            filters,
            options,
            plan,
            signal,
        )))
    }

    fn plan_publish(&mut self, options: &OutboxPublishOptions) -> Result<OutboxRelayPlan, String> {
        let mut host = self.host();
        let signer = host.get_signer_pubkey.as_mut().ok_or(PUBLISH_DENIED)?;
        let key = signer()?;
        host.publish_targets(&key, options, true)
    }

    fn publish_with_plan(
        &mut self,
        template: &Value,
        plan: &OutboxRelayPlan,
        signal: &ApprovalSignal,
    ) -> Result<OutboxPublishResult, String> {
        let mut host = self.host();
        let failure = |reason: &str| Ok(OutboxPublishResult::failure(reason));
        if signal.aborted() {
            return failure(POLICY_DENIED);
        }
        if plan.relays.is_empty() || !host.relay_pool.is_available() {
            return failure(UNAVAILABLE);
        }
        if plan.relays.iter().any(|url| !host.allowed(url))
            || plan
                .required_relays
                .iter()
                .any(|url| !plan.relays.contains(url))
        {
            return failure(POLICY_DENIED);
        }
        let Ok(event) = host.sign(template) else {
            return failure(PUBLISH_DENIED);
        };
        if signal.aborted() {
            return failure(POLICY_DENIED);
        }
        Ok(host.dispatch(event, plan))
    }

    fn publish(
        &mut self,
        template: &Value,
        options: &OutboxPublishOptions,
    ) -> Result<OutboxPublishResult, String> {
        let mut host = self.host();
        // Trusted direct callers can supply only a signer. The service uses
        // plan_publish and publish_with_plan whenever scoped approval is active.
        if !host.relay_pool.is_available() {
            return Ok(OutboxPublishResult::failure(UNAVAILABLE));
        }
        let event = match host.sign(template) {
            Ok(event) => event,
            Err(reason) => return Ok(OutboxPublishResult::failure(&reason)),
        };
        let key = event["pubkey"].as_str().unwrap_or_default();
        match host.publish_targets(key, options, false) {
            Ok(plan) if !plan.relays.is_empty() => Ok(host.dispatch(event, &plan)),
            result => {
                let reason = result.err().unwrap_or_else(|| UNAVAILABLE.to_owned());
                Ok(OutboxPublishResult {
                    event_id: event["id"].as_str().map(str::to_owned),
                    event: Some(event),
                    ..OutboxPublishResult::failure(&reason)
                })
            }
        }
    }
}
