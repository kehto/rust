//! Shared in-memory Nostr store. One publication can feed several mock domains.

use crate::{FIXTURES, MOCK_EPOCH_SECONDS, MOCK_STORE_EVENTS, build_mock_event};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Weak};

/// Extract a NIP-33 event identifier. Missing identifiers use the empty string.
pub fn event_identifier(event: &Value) -> &str {
    items(&event["tags"])
        .iter()
        .find(|t| t[0] == "d")
        .and_then(|t| t[1].as_str())
        .unwrap_or_default()
}

pub(crate) fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(crate) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(crate) fn strings(v: &Value) -> impl Iterator<Item = &str> {
    items(v).iter().filter_map(Value::as_str)
}

/// Accept a single filter or discard non-object items in an array of filters.
pub fn normalize_filters(raw: &Value) -> Option<Vec<Value>> {
    if raw.is_object() {
        return Some(vec![raw.clone()]);
    }
    let filters: Vec<_> = items(raw)
        .iter()
        .filter(|v| v.is_object())
        .cloned()
        .collect();
    (!filters.is_empty()).then_some(filters)
}

/// Match Nostr ID and author prefixes, kinds, timestamps and tag filters.
pub fn matches_nostr_filter(event: &Value, filter: &Value) -> bool {
    for (field, key) in [("ids", "id"), ("authors", "pubkey")] {
        if let Some(prefixes) = filter.get(field)
            && !strings(prefixes).any(|p| text(&event[key]).starts_with(p))
        {
            return false;
        }
    }
    if let Some(kinds) = filter.get("kinds")
        && !items(kinds).contains(&event["kind"])
    {
        return false;
    }
    let at = event["created_at"].as_i64().unwrap_or_default();
    if filter["since"].as_i64().is_some_and(|n| at < n)
        || filter["until"].as_i64().is_some_and(|n| at > n)
    {
        return false;
    }
    filter.as_object().is_some_and(|map| {
        map.iter().all(|(key, values)| {
            let Some(tag) = key.strip_prefix('#') else {
                return true;
            };
            items(&event["tags"])
                .iter()
                .any(|entry| entry[0] == tag && items(values).contains(&entry[1]))
        })
    })
}

/// Query using the web fixture's OR semantics, creation order and smallest explicit limit.
pub fn query_nostr_events(events: &[Value], filters: &[Value]) -> Vec<Value> {
    let mut matched: Vec<_> = events
        .iter()
        .filter(|e| filters.iter().any(|f| matches_nostr_filter(e, f)))
        .collect();
    matched.sort_by(|a, b| {
        b["created_at"]
            .as_i64()
            .cmp(&a["created_at"].as_i64())
            .then_with(|| text(&a["id"]).cmp(text(&b["id"])))
    });
    let limit = filters
        .iter()
        .filter_map(|f| f["limit"].as_u64())
        .min()
        .unwrap_or(u64::MAX);
    matched.into_iter().take(limit as usize).cloned().collect()
}

/// Expand NIP-65 relay tags into read and write flags.
pub fn parse_relay_tags(event: &Value) -> Vec<Value> {
    items(&event["tags"])
        .iter()
        .filter(|t| t[0] == "r" && t[1].is_string())
        .map(|t| json!({"url": t[1], "read": t[2]!="write", "write": t[2]!="read"}))
        .collect()
}

type Callback = dyn Fn(&Value, &[String]) + Send + Sync;

/// Retain this handle for as long as new events should be delivered.
#[derive(Clone)]
pub struct EventListener {
    callback: Arc<Callback>,
}

struct Records {
    events: Vec<Value>,
    sequence: u64,
    now_ms: u64,
    listeners: Vec<Weak<Callback>>,
}

/// A cloneable handle to the same event records and subscription listeners.
///
/// ```
/// use kehto_mocks::{create_mock_nostr_store, mock_pubkey};
/// use serde_json::json;
/// let store = create_mock_nostr_store();
/// let event = store.publish(&json!({"kind":1,"content":"Hello"}),&mock_pubkey("bob"));
/// assert_eq!(store.get(event["id"].as_str().unwrap()), Some(event));
/// ```
#[derive(Clone)]
pub struct MockNostrStore {
    seed: Arc<Vec<Value>>,
    records: Arc<Mutex<Records>>,
}

/// Build the default event store from the web fixtures.
pub fn create_mock_nostr_store() -> MockNostrStore {
    MockNostrStore::new(MOCK_STORE_EVENTS.clone(), MOCK_EPOCH_SECONDS * 1000)
}

impl MockNostrStore {
    /// Start a store with custom events and a deterministic clock in milliseconds.
    pub fn new(seed: Vec<Value>, now_ms: u64) -> Self {
        Self {
            seed: Arc::new(seed.clone()),
            records: Arc::new(Mutex::new(Records {
                events: seed,
                sequence: 0,
                now_ms,
                listeners: vec![],
            })),
        }
    }

    fn records(&self) -> std::sync::MutexGuard<'_, Records> {
        self.records.lock().expect("mock event storage")
    }

    /// Set the clock for subsequently created events.
    pub fn set_time(&self, now_ms: u64) {
        self.records().now_ms = now_ms;
    }

    /// Return a snapshot in insertion order.
    pub fn events(&self) -> Vec<Value> {
        self.records().events.clone()
    }

    /// Match any filter in the provided array.
    pub fn query(&self, filters: &[Value]) -> Vec<Value> {
        query_nostr_events(&self.records().events, filters)
    }

    /// Find a single event by exact ID.
    pub fn get(&self, id: &str) -> Option<Value> {
        self.records()
            .events
            .iter()
            .find(|e| e["id"] == id)
            .cloned()
    }

    /// Look up the latest event by kind, author and optional identifier.
    pub fn latest(&self, kind: u64, pubkey: &str, identifier: Option<&str>) -> Option<Value> {
        self.records()
            .events
            .iter()
            .filter(|e| {
                e["kind"] == kind
                    && e["pubkey"] == pubkey
                    && identifier.is_none_or(|id| event_identifier(e) == id)
            })
            .max_by_key(|e| e["created_at"].as_u64())
            .cloned()
    }

    /// Construct a mock event with a monotonically numbered fixture label.
    pub fn sign(&self, template: &Value, pubkey: &str) -> Value {
        let mut r = self.records();
        r.sequence += 1;
        let mut event = build_mock_event(&format!("store:{}", r.sequence), template);
        event["pubkey"] = json!(pubkey);
        if !template["created_at"].is_u64() {
            event["created_at"] = json!(r.now_ms / 1000);
        }
        event
    }

    /// Insert a record once, replacing earlier replaceable and addressable events.
    /// Observers run outside the store lock, so they can perform queries.
    pub fn add(&self, event: &Value) -> bool {
        self.add_for(event, None, std::iter::empty())
    }

    /// Keep a fixture's plaintext local to the originating mock's subscriptions.
    /// The shared store and observers from other domains see the stored event.
    pub(crate) fn add_for<'a>(
        &self,
        event: &Value,
        original: Option<&Value>,
        local: impl Iterator<Item = &'a EventListener> + Clone,
    ) -> bool {
        let observers = {
            let mut r = self.records();
            if r.events.iter().any(|e| e["id"] == event["id"]) {
                return false;
            }
            let kind = event["kind"].as_u64().unwrap_or_default();
            if matches!(kind,0|3|10000..=19999|30000..=39999) {
                r.events.retain(|e| {
                    e["kind"] != kind
                        || e["pubkey"] != event["pubkey"]
                        || (kind >= 30000 && event_identifier(e) != event_identifier(event))
                });
            }
            r.events.push(event.clone());
            r.listeners.retain(|l| l.strong_count() > 0);
            r.listeners
                .iter()
                .filter_map(Weak::upgrade)
                .collect::<Vec<_>>()
        };
        let hints = self.hints_for(event);
        for observer in observers {
            let visible = original
                .filter(|_| {
                    local
                        .clone()
                        .any(|listener| Arc::ptr_eq(&listener.callback, &observer))
                })
                .unwrap_or(event);
            observer(visible, &hints);
        }
        true
    }

    /// Construct and insert a fixture, notifying all live subscribers.
    pub fn publish(&self, template: &Value, pubkey: &str) -> Value {
        let event = self.sign(template, pubkey);
        self.add(&event);
        event
    }

    /// Observe new records. Dropping every copy of the handle unregisters the observer.
    pub fn on_event(
        &self,
        listener: impl Fn(&Value, &[String]) + Send + Sync + 'static,
    ) -> EventListener {
        let callback: Arc<Callback> = Arc::new(listener);
        self.records().listeners.push(Arc::downgrade(&callback));
        EventListener { callback }
    }

    /// Return a NIP-65 relay list if available.
    pub fn relay_list(&self, pubkey: &str) -> Option<Vec<Value>> {
        self.latest(10002, pubkey, None)
            .as_ref()
            .map(parse_relay_tags)
    }

    /// Return write relays, falling back to the fixture discovery list.
    pub fn hints_for(&self, event: &Value) -> Vec<String> {
        let writes: Vec<_> = self
            .relay_list(text(&event["pubkey"]))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r["write"] == true)
            .map(|r| text(&r["url"]).to_owned())
            .collect();
        if writes.is_empty() {
            strings(&FIXTURES["MOCK_FALLBACK_RELAYS"])
                .map(str::to_owned)
                .collect()
        } else {
            writes
        }
    }

    /// Wrap an event with advisory relay hints.
    pub fn to_result(&self, event: &Value) -> Value {
        json!({"event":event,"sidecar":{"relayHints":self.hints_for(event)}})
    }

    /// Restore the seed events and reset the signing sequence.
    pub fn reset(&self) {
        let mut r = self.records();
        r.events = self.seed.as_ref().clone();
        r.sequence = 0;
    }
}

/// Deserialize the request into the shape expected by a mock route.
/// Borrowed fields can point directly at the input envelope.
pub fn as_request<'a, T: serde::Deserialize<'a>>(message: &'a Value) -> serde_json::Result<T> {
    T::deserialize(message)
}
