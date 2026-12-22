//! Reference relay-pool and coordinated-cache handlers for NAP-RELAY #2 at 9f30b35.

use std::{
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};

use indexmap::IndexSet;
use kehto_runtime::{
    ApprovalSignal, DeliveryWaker, RelayItem, RelayOperationPlan, RelayPlanningServiceHandler,
    RelayPoolAdapter, RelaySubscriptionHandle, ServiceDescriptor, ServiceHandler,
    ServiceRuntimeContext, create_relay_event_result_with_hints, matches_any_filter,
};
use serde_json::{Value, json};

use super::{
    RelayCallback, RelayDelivery, default_relay_allowed,
    delivery::{BUFFER_LIMIT, DeliveryQueue},
    parse_relay_url,
};
use crate::CacheServiceOptions;

const EOSE_TIMEOUT_MS: u64 = 15_000;
const INVALID_DESTINATION: &str = "invalid relay destination";

/// A host's relay backend. A [`RelayPoolAdapter`] can also be used directly.
///
/// Check DNS and private addresses at connection time. An empty URL list
/// permits local work only. Every callback event must be signature-verified,
/// and transport error reasons sent to applets must be safe to disclose.
pub trait RelayPoolServiceOptions: Send {
    /// Subscribe to exactly these URLs. `from_hint` identifies an explicit selection.
    /// The callback accepts both immediate and subsequent deliveries.
    fn subscribe(
        &mut self,
        filters: &[Value],
        callback: RelayCallback,
        relay_urls: &[String],
        from_hint: bool,
    ) -> Result<RelaySubscriptionHandle, String>;

    /// Publish this already signed event to precisely the approved destinations.
    fn publish_to_relays(&mut self, relay_urls: &[String], event: &Value) -> Result<(), String>;

    /// Choose a relay tier before approval, without opening a connection.
    fn select_relay_tier(&mut self, filters: &[Value]) -> Vec<String>;

    /// Choose a distinct publish tier when the backend separates reads and writes.
    fn select_publish_relay_tier(&mut self) -> Vec<String> {
        self.select_relay_tier(&[])
    }

    /// Check a syntactically valid scoped relay against host policy.
    fn is_relay_allowed(&self, url: &str) -> bool {
        default_relay_allowed(url, &[])
    }

    /// Whether this backend currently accepts work.
    fn is_available(&self) -> bool;
}

impl<T: RelayPoolAdapter> RelayPoolServiceOptions for T {
    fn subscribe(
        &mut self,
        filters: &[Value],
        callback: RelayCallback,
        urls: &[String],
        _: bool,
    ) -> Result<RelaySubscriptionHandle, String> {
        self.subscribe_to_relays(
            urls,
            filters,
            Box::new(move |item| {
                callback(match item {
                    RelayItem::Event(event) => RelayDelivery::event(event),
                    RelayItem::Eose => RelayDelivery::Eose,
                    RelayItem::Closed(reason) => RelayDelivery::Closed(Some(reason)),
                })
            }),
        )
    }

    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        RelayPoolAdapter::publish_to_relays(self, urls, event)
    }

    fn select_relay_tier(&mut self, filters: &[Value]) -> Vec<String> {
        RelayPoolAdapter::select_relay_tier(self, filters)
    }

    fn is_available(&self) -> bool {
        RelayPoolAdapter::is_available(self)
    }
}

/// Backends and end-of-stored-events deadline for [`create_coordinated_relay`].
pub struct CoordinatedRelayOptions {
    /// Transport selected by the host.
    pub relay_pool: Box<dyn RelayPoolServiceOptions>,
    /// Local event cache, queried only for unscoped subscriptions.
    pub cache: Box<dyn CacheServiceOptions>,
    /// Fallback deadline in milliseconds, default 15 seconds.
    pub eose_timeout_ms: u64,
}

impl CoordinatedRelayOptions {
    /// Pair an event store with a relay pool using the web package's timeout.
    pub fn new(
        relay_pool: impl RelayPoolServiceOptions + 'static,
        cache: impl CacheServiceOptions + 'static,
    ) -> Self {
        Self {
            relay_pool: Box::new(relay_pool),
            cache: Box::new(cache),
            eose_timeout_ms: EOSE_TIMEOUT_MS,
        }
    }
}

/// An adapter for relay subscriptions and signed publishes, optionally backed by a cache.
///
/// Register it as `relay` in the runtime. The runtime translates `relay.query`
/// into a temporary subscription, closes it at EOSE and collects the results.
/// It also signs publishes and mediates encryption. The raw handler is for
/// trusted host code that already ran those checks. Execution retains the
/// approval signal for the lifetime of a subscription. Cancellation stops
/// callbacks immediately and releases the handle at the next drain or close.
pub struct RelayPoolService {
    pool: Box<dyn RelayPoolServiceOptions>,
    cache: Option<Box<dyn CacheServiceOptions>>,
    timeout: Duration,
    waker: Option<DeliveryWaker>,
    live: BTreeMap<(String, String), Reader>,
}

/// Wrap a relay backend for registration in a runtime.
///
/// ```
/// use kehto_services::{RelayPoolServiceOptions, create_relay_pool_service};
/// use kehto_runtime::ServiceHandler;
/// fn register_pool(pool: impl RelayPoolServiceOptions + 'static) -> Box<dyn ServiceHandler> {
///     Box::new(create_relay_pool_service(pool))
/// }
/// ```
pub fn create_relay_pool_service(
    options: impl RelayPoolServiceOptions + 'static,
) -> RelayPoolService {
    RelayPoolService {
        pool: Box::new(options),
        cache: None,
        timeout: Duration::from_millis(EOSE_TIMEOUT_MS),
        live: BTreeMap::new(),
        waker: None,
    }
}

/// Merge a local cache and a relay pool, deduplicating by event ID before delivery.
///
/// A scoped relay request bypasses tier selection and cache reads, because an
/// unscoped cache cannot establish the event came from that relay. Only a
/// successful publish writes through to the cache.
///
/// ```
/// use kehto_services::{CacheServiceOptions, RelayPoolServiceOptions, CoordinatedRelayOptions,
///     create_coordinated_relay, RelayPoolService};
/// fn feed(pool: impl RelayPoolServiceOptions + 'static,
///         cache: impl CacheServiceOptions + 'static) -> RelayPoolService {
///     create_coordinated_relay(CoordinatedRelayOptions::new(pool, cache))
/// }
/// ```
pub fn create_coordinated_relay(options: CoordinatedRelayOptions) -> RelayPoolService {
    RelayPoolService {
        pool: options.relay_pool,
        cache: Some(options.cache),
        timeout: Duration::from_millis(options.eose_timeout_ms),
        live: BTreeMap::new(),
        waker: None,
    }
}

struct Reader {
    signal: ApprovalSignal,
    filters: Vec<Value>,
    urls: Vec<String>,
    queue: DeliveryQueue<RelayDelivery>,
    seen: Option<HashSet<String>>,
    started: Instant,
    eose_sent: bool,
    _handle: RelaySubscriptionHandle,
}

fn store(cache: &mut Option<Box<dyn CacheServiceOptions>>, event: &Value, signal: &ApprovalSignal) {
    if let Some(cache) = cache.as_mut().filter(|cache| cache.is_available())
        && !signal.aborted()
    {
        let _ = cache.store(event);
    }
}

fn deliver(
    sub_id: &str,
    event: Value,
    observed: &[String],
    seen: &mut Option<HashSet<String>>,
    send: &mut dyn FnMut(Value),
) {
    if let Some(seen) = seen
        && !event["id"]
            .as_str()
            .is_some_and(|id| seen.insert(id.to_owned()))
    {
        return;
    }
    let result = create_relay_event_result_with_hints(event, observed);
    send(json!({"type":"relay.event","subId":sub_id,"result":result}));
}

impl Reader {
    fn eose(&mut self, sub_id: &str, send: &mut dyn FnMut(Value)) {
        if !self.eose_sent {
            self.eose_sent = true;
            send(json!({"type":"relay.eose","subId":sub_id}));
        }
    }

    fn drain(
        &mut self,
        sub_id: &str,
        timeout: Duration,
        cache: &mut Option<Box<dyn CacheServiceOptions>>,
        send: &mut dyn FnMut(Value),
    ) -> bool {
        self.queue.begin_drain();
        if self.queue.overflowed() {
            send(json!({"type":"relay.closed","subId":sub_id,"reason":"relay queue full"}));
            return false;
        }
        for _ in 0..BUFFER_LIMIT {
            if self.signal.aborted() {
                return false;
            }
            let Some(item) = self.queue.pop() else { break };
            match item {
                RelayDelivery::Event {
                    event,
                    observed_relay_urls,
                } => {
                    if !matches_any_filter(&event, &self.filters) {
                        continue;
                    }
                    store(cache, &event, &self.signal);
                    let hints = observed_relay_urls.as_deref().unwrap_or(&self.urls);
                    deliver(sub_id, event, hints, &mut self.seen, send);
                }
                RelayDelivery::Eose => self.eose(sub_id, send),
                RelayDelivery::Closed(reason) => {
                    let mut closed = json!({"type":"relay.closed","subId":sub_id});
                    if let Some(reason) = reason {
                        closed["reason"] = Value::String(reason);
                    }
                    send(closed);
                    return false;
                }
            }
        }
        if self.started.elapsed() >= timeout {
            self.eose(sub_id, send);
        }
        !self.signal.aborted()
    }
}

fn filters(message: &Value) -> &[Value] {
    message["filters"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn hint(message: &Value) -> Option<&str> {
    message["relay"].as_str().filter(|s| !s.is_empty())
}

impl RelayPoolService {
    fn subscribe(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        let Some(sub_id) = message["subId"].as_str() else {
            return;
        };
        let key = (window_id.to_owned(), sub_id.to_owned());
        self.live.remove(&key);
        let from_hint = hint(message).is_some();
        let filters = filters(message);
        let mut seen = self.cache.as_ref().map(|_| HashSet::new());
        if !from_hint
            && let Some(cache) = self.cache.as_mut().filter(|cache| cache.is_available())
            && !signal.aborted()
            && let Ok(events) = cache.query(filters)
        {
            for event in events {
                if signal.aborted() {
                    return;
                }
                if matches_any_filter(&event, filters) {
                    deliver(sub_id, event, &[], &mut seen, send);
                }
            }
        }
        if !self.pool.is_available() {
            send(json!({"type":"relay.eose","subId":sub_id}));
            return;
        }

        if signal.aborted() {
            return;
        }
        let queue = DeliveryQueue::new(self.waker.clone());
        let enqueue = queue.callback(std::convert::identity);
        let active = signal.clone();
        let callback = Box::new(move |item| !active.aborted() && enqueue(item));
        let handle = self
            .pool
            .subscribe(filters, callback, &plan.relay_urls, from_hint);
        let Ok(handle) = handle else {
            send(
                json!({"type":"relay.closed","subId":sub_id,"reason":"relay subscription failed"}),
            );
            return;
        };
        let mut reader = Reader {
            signal: signal.clone(),
            filters: filters.to_owned(),
            urls: plan.relay_urls.clone(),
            queue,
            seen,
            started: Instant::now(),
            eose_sent: false,
            _handle: handle,
        };
        if reader.drain(sub_id, self.timeout, &mut self.cache, send) {
            self.live.insert(key, reader);
        }
    }

    fn close(&mut self, window_id: &str, message: &Value) {
        if let Some(sub_id) = message["subId"].as_str() {
            self.live.remove(&(window_id.to_owned(), sub_id.to_owned()));
        }
    }

    fn publish(
        &mut self,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        let event = &message["event"];
        let outcome = if !event.is_object() {
            Err("invalid event".into())
        } else if !self.pool.is_available() {
            Err("no relay pool available".into())
        } else {
            if signal.aborted() {
                return;
            }
            self.pool.publish_to_relays(&plan.relay_urls, event)
        };
        if signal.aborted() {
            return;
        }
        let ty = format!("{}.result", message["type"].as_str().unwrap_or_default());
        let id = message["id"].as_str().unwrap_or_default();
        send(match outcome {
            Ok(()) => {
                store(&mut self.cache, event, signal);
                json!({"type":ty,"id":id,"ok":true,"event":event,"eventId":event["id"]})
            }
            Err(error) => {
                let reason = if error.is_empty() {
                    "publish failed"
                } else {
                    &error
                };
                json!({"type":ty,"id":id,"ok":false,"error":reason})
            }
        })
    }
}

impl RelayPlanningServiceHandler for RelayPoolService {
    fn plan_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
    ) -> Result<RelayOperationPlan, String> {
        let operation = match message["type"].as_str() {
            Some("relay.query") => "query",
            Some("relay.publish") => "publish",
            Some("relay.publishEncrypted") => "publishEncrypted",
            _ => "subscribe",
        };
        let selected = if matches!(operation, "publish" | "publishEncrypted") {
            self.pool.select_publish_relay_tier()
        } else if let Some(url) = hint(message) {
            // The runtime diagnoses Kehto's relay.query.relay compatibility path.
            if parse_relay_url(url).is_none() || !self.pool.is_relay_allowed(url) {
                return Err(INVALID_DESTINATION.into());
            }
            vec![url.to_owned()]
        } else {
            self.pool.select_relay_tier(filters(message))
        };
        let mut urls = IndexSet::new();
        for url in &selected {
            let url = url.trim();
            if !url.is_empty() {
                parse_relay_url(url).ok_or(INVALID_DESTINATION)?;
                urls.insert(url.to_owned());
            }
        }
        Ok(RelayOperationPlan {
            operation: operation.into(),
            local_only: urls.is_empty(),
            relay_urls: urls.into_iter().collect(),
        })
    }

    fn execute_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        if signal.aborted() {
            return;
        }
        let emit = &mut |value| {
            if !signal.aborted() {
                send(value)
            }
        };
        match message["type"].as_str() {
            Some("relay.subscribe") => self.subscribe(window_id, message, plan, signal, emit),
            Some("relay.close") => self.close(window_id, message),
            Some("relay.publish" | "relay.publishEncrypted") => {
                self.publish(message, plan, signal, emit)
            }
            _ => {}
        }
    }
}

impl ServiceHandler for RelayPoolService {
    fn descriptor(&self) -> ServiceDescriptor {
        let name = if self.cache.is_some() {
            "relay"
        } else {
            "relay-pool"
        };
        ServiceDescriptor::new(name, "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.waker = context.delivery_waker();
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        match message["type"].as_str() {
            Some("relay.close") => self.close(window_id, message),
            Some("relay.subscribe" | "relay.publish" | "relay.publishEncrypted") => {
                match self.plan_relay_operation(window_id, message) {
                    Ok(plan) => self.execute_relay_operation(
                        window_id,
                        message,
                        &plan,
                        &ApprovalSignal::default(),
                        send,
                    ),
                    Err(reason) if message["type"] == "relay.subscribe" => {
                        if let Some(sub) = message["subId"].as_str() {
                            self.live.remove(&(window_id.to_owned(), sub.to_owned()));
                            send(json!({"type":"relay.closed","subId":sub,"reason":reason}));
                        }
                    }
                    Err(error) => send(json!({
                        "type":format!("{}.result",message["type"].as_str().unwrap_or_default()),
                        "id":message["id"], "ok":false, "error":error,
                    })),
                }
            }
            _ => {}
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.live.retain(|(window, sub), reader| {
            let signal = reader.signal.clone();
            reader.drain(sub, self.timeout, &mut self.cache, &mut |value| {
                if !signal.aborted() {
                    send(window, value)
                }
            })
        });
    }

    fn on_window_destroyed(&mut self, window_id: &str) {
        self.live.retain(|(window, _), _| window != window_id);
    }

    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("relay:read")) {
            self.on_window_destroyed(window_id);
        }
    }

    fn on_unregistered(&mut self) {
        self.live.clear();
        self.waker = None;
    }
}
