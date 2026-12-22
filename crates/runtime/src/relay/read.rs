use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

use serde_json::{Value, json};

use super::buffer::{Key, key};
use super::handler::{PendingRelayPlan, RelayHandler, RelayService, failure, text};
use super::plan::{CANCELLED, filters, hint};
use super::{
    RelayItem, RelayOptions, RelaySubscriptionHandle, create_relay_event_result,
    create_relay_event_result_with_hints, is_shell_kind_query, relay_event_result_from_carrier,
};
use crate::{ApprovalSignal, RelayOperationPlan};

const CARRIER_WARNING: &str = "[KEHTO_COMPAT_RELAY_EVENT_CARRIER] Send result.event and result.sidecar in relay.event. Top-level event, relay and resources fields are deprecated. Warned once per relay handler.";
pub(super) const TIMEOUT_SECONDS: u64 = 15;

/// Each pool callback has its own channel. Dropping the receiver invalidates
/// that callback even when the next registration reuses the same subId.
struct Inbox {
    queue: Receiver<RelayItem>,
    overflow: Arc<AtomicBool>,
    _subscription: RelaySubscriptionHandle,
}

impl Inbox {
    fn open(
        options: &mut RelayOptions,
        urls: &[String],
        filters: &[Value],
    ) -> Result<Option<Self>, String> {
        let Some(pool) = options
            .relay_pool
            .as_mut()
            .filter(|pool| pool.is_available())
        else {
            return Ok(None);
        };
        let (sender, queue) = mpsc::sync_channel(options.queue_capacity);
        let full = Arc::new(AtomicBool::new(false));
        let overflow = full.clone();
        let receive = Box::new(move |item| {
            if full.load(Ordering::Acquire) {
                return false;
            }
            if sender.try_send(item).is_err() {
                full.store(true, Ordering::Release);
                return false;
            }
            true
        });
        let handle = pool.subscribe_to_relays(urls, filters, receive)?;
        Ok(Some(Self {
            queue,
            overflow,
            _subscription: handle,
        }))
    }

    fn next(&self) -> Option<RelayItem> {
        if self.overflow.load(Ordering::Acquire) {
            Some(RelayItem::Closed("relay queue full".into()))
        } else {
            self.queue.try_recv().ok()
        }
    }
}

struct Query {
    id: String,
    events: Vec<Value>,
}

pub(super) struct Reader {
    pub signal: ApprovalSignal,
    pub service: bool,
    pub scoped: bool,
    query: Option<Query>,
    filters: Vec<Value>,
    seen: HashSet<String>,
    deadline: Option<u64>,
    relay_urls: Vec<String>,
    inbox: Option<Inbox>,
}

impl Reader {
    pub(super) fn query_id(&self) -> Option<&str> {
        self.query.as_ref().map(|q| q.id.as_str())
    }

    pub(super) fn expired(&self, now: u64) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    fn event(&mut self, sub_id: &str, result: Value, send: &mut dyn FnMut(Value)) {
        let Some(id) = result["event"]["id"].as_str() else {
            return;
        };
        if !super::matches_any_filter(&result["event"], &self.filters)
            || !self.seen.insert(id.into())
        {
            return;
        }
        if let Some(query) = &mut self.query {
            query.events.push(result);
        } else {
            send(json!({"type":"relay.event","subId":sub_id,"result":result}));
        }
    }

    fn eose(&mut self, sub_id: &str, send: &mut dyn FnMut(Value)) -> bool {
        if let Some(query) = &mut self.query {
            send(
                json!({"type":"relay.query.result","id":query.id,"events":std::mem::take(&mut query.events)}),
            );
            return true;
        }
        if self.deadline.take().is_some() {
            send(json!({"type":"relay.eose","subId":sub_id}));
        }
        false
    }

    pub(super) fn error(&self, sub_id: &str, reason: &str) -> Value {
        if let Some(id) = self.query_id() {
            json!({"type":"relay.query.result","id":id,"error":reason})
        } else {
            json!({"type":"relay.closed","subId":sub_id,"reason":reason})
        }
    }
}

impl RelayHandler {
    pub(super) fn is_query(&self, window_id: &str, sub_id: &str) -> bool {
        self.reads
            .get(&key(window_id, sub_id))
            .is_some_and(|r| r.query.is_some())
    }

    pub(super) fn open_read(
        &mut self,
        request: PendingRelayPlan,
        plan: RelayOperationPlan,
        signal: ApprovalSignal,
        mut service: RelayService<'_>,
        send: &mut dyn FnMut(Value),
    ) {
        let window = &request.window_id;
        let mut message = request.message;
        let query = request.operation == "query";
        let id = text(&message, "id").to_owned();
        if query {
            let Some(random) = (self.options.random_id)() else {
                send(failure(&message, "relay query failed"));
                return;
            };
            let sub_id = format!("__query__:{id}:{:032x}", u128::from_be_bytes(random));
            if self.reads.contains_key(&key(window, &sub_id)) {
                send(failure(&message, "relay query failed"));
                return;
            }
            message["type"] = json!("relay.subscribe");
            message["subId"] = json!(sub_id);
        }
        let sub_id = text(&message, "subId");
        let target = key(window, sub_id);
        let filters = filters(&message);
        let shell_only = is_shell_kind_query(filters);
        let scoped = hint(&message).is_some() && !shell_only;
        self.close_read(&target, service.as_deref_mut());
        let reader = Reader {
            signal,
            service: service.is_some(),
            scoped,
            query: query.then_some(Query {
                id,
                events: Vec::new(),
            }),
            filters: filters.to_vec(),
            seen: HashSet::new(),
            deadline: Some((self.options.now)().saturating_add(TIMEOUT_SECONDS)),
            relay_urls: plan.relay_urls.clone(),
            inbox: None,
        };
        if !query {
            self.buffer.subscribe(window, sub_id, filters.to_vec());
        }
        self.reads.insert(target.clone(), reader);
        // Unscoped cache entries have no proof of origin. A scoped subscription
        // may only receive events observed by the chosen transport.
        if !scoped {
            self.replay_local(&target, service.is_none() && !shell_only, send);
        }
        if self.reads[&target].signal.aborted() {
            self.close_read(&target, service);
        } else if let Some(handler) = service {
            let mut finished = false;
            handler.execute_relay_operation(window, &message, &plan, &mut |reply| {
                if !finished && text(&reply, "subId") == sub_id {
                    finished = self.service_delivery(&target, &reply, send);
                }
            });
            if finished {
                self.close_read(&target, Some(handler));
            }
        } else {
            self.open_pool(&target, shell_only, send);
        }
    }

    fn replay_local(&mut self, target: &Key, use_cache: bool, send: &mut dyn FnMut(Value)) {
        let reader = &self.reads[target];
        let mut events: Vec<_> = self
            .buffer
            .get_buffered_events()
            .iter()
            .filter(|event| super::matches_any_filter(event, &reader.filters))
            .cloned()
            .collect();
        if use_cache
            && let Some(cache) = self
                .options
                .cache
                .as_mut()
                .filter(|cache| cache.is_available())
            && let Ok(cached) = cache.query(&reader.filters)
        {
            events.extend(cached);
        }
        for event in events {
            self.read_event(target, create_relay_event_result(event, None), send);
        }
    }

    fn open_pool(&mut self, target: &Key, shell_only: bool, send: &mut dyn FnMut(Value)) {
        let reader = self.reads.get_mut(target).expect("reader just installed");
        let inbox = if shell_only {
            Ok(None)
        } else {
            Inbox::open(&mut self.options, &reader.relay_urls, &reader.filters)
        };
        let done = match inbox {
            Ok(None) => reader.eose(&target.1, send),
            Ok(Some(inbox)) => {
                reader.inbox = Some(inbox);
                self.drain_pool(target, send)
            }
            Err(_) => {
                let reason = if reader.query.is_some() {
                    "relay query failed"
                } else {
                    "relay subscription failed"
                };
                send(reader.error(&target.1, reason));
                true
            }
        };
        if done {
            self.close_read(target, None);
        }
    }

    /// Return true when a query has settled or the transport must be retired.
    pub(super) fn drain_pool(&mut self, target: &Key, send: &mut dyn FnMut(Value)) -> bool {
        for _ in 0..=self.options.queue_capacity {
            let reader = &self.reads[target];
            if reader.signal.aborted() {
                if reader.query.is_some() {
                    send(reader.error(&target.1, CANCELLED));
                }
                return true;
            }
            let Some(item) = reader.inbox.as_ref().and_then(Inbox::next) else {
                break;
            };
            match item {
                RelayItem::Eose => {
                    if self.end_read(target, send) {
                        return true;
                    }
                }
                RelayItem::Closed(reason) => {
                    let reason = if reader.query.is_some() {
                        "relay query closed"
                    } else {
                        &reason
                    };
                    send(reader.error(&target.1, reason));
                    return true;
                }
                RelayItem::Event(event) => {
                    let result = create_relay_event_result_with_hints(event, &reader.relay_urls);
                    if let Some(cache) = self
                        .options
                        .cache
                        .as_mut()
                        .filter(|cache| cache.is_available())
                    {
                        cache.store(&result["event"]);
                    }
                    self.read_event(target, result, send);
                }
            }
        }
        false
    }

    pub(super) fn end_read(&mut self, target: &Key, send: &mut dyn FnMut(Value)) -> bool {
        self.reads
            .get_mut(target)
            .is_some_and(|r| r.eose(&target.1, send))
    }

    pub(super) fn service_delivery(
        &mut self,
        target: &Key,
        message: &Value,
        send: &mut dyn FnMut(Value),
    ) -> bool {
        let reader = &self.reads[target];
        if reader.signal.aborted() {
            if reader.query.is_some() {
                send(reader.error(&target.1, CANCELLED));
            }
            return true;
        }
        match text(message, "type") {
            "relay.eose" => return self.end_read(target, send),
            "relay.closed" => {
                if reader.query.is_some() {
                    send(reader.error(&target.1, "relay query closed"));
                } else {
                    send(message.clone());
                }
                return true;
            }
            "relay.event" => {
                if let Some(result) = relay_event_result_from_carrier(message) {
                    if !message["result"]["event"].is_object() {
                        self.warn_once(CARRIER_WARNING);
                    }
                    self.read_event(target, result, send);
                }
            }
            _ => {}
        }
        false
    }

    pub(super) fn decrypt_received(&mut self, window: &str, event: &mut Value) -> bool {
        if !(self.options.is_encrypted)(event) {
            return true;
        }
        let Some(signer) = &mut self.options.signer else {
            return false;
        };
        let Ok(content) = signer.decrypt(window, event) else {
            return false;
        };
        if event["content"] == content {
            return false;
        }
        event["content"] = Value::String(content);
        true
    }

    fn read_event(&mut self, target: &Key, mut result: Value, send: &mut dyn FnMut(Value)) {
        if self.reads[target].signal.aborted()
            || !self.decrypt_received(&target.0, &mut result["event"])
        {
            return;
        }
        if let Some(resources) = result["sidecar"]["resources"].as_array() {
            let allowed = self.options.allow_resource.as_ref();
            let resources: Vec<_> = resources
                .iter()
                .filter(|entry| allowed.is_some_and(|check| check(&target.0, entry)))
                .cloned()
                .collect();
            result["sidecar"]["resources"] = Value::Array(resources);
            result =
                create_relay_event_result(result["event"].take(), Some(result["sidecar"].take()));
        }
        if let Some(reader) = self.reads.get_mut(target).filter(|r| !r.signal.aborted()) {
            reader.event(&target.1, result, send);
        }
    }
}
