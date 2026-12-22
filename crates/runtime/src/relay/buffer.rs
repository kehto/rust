use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};

use super::create_relay_event_result;

/// Default number of locally buffered events, matching the web runtime.
pub const RING_BUFFER_SIZE: usize = 100;

/// Match the web runtime's NIP-01 filters, including ID and author prefixes.
///
/// Within one filter the constraints are ANDed. A `limit` controls the size of
/// a relay result set, so it has no effect on a single event comparison.
///
/// ```
/// use kehto_runtime::matches_filter;
/// use serde_json::json;
/// let event = json!({"kind": 1, "pubkey": "abcdef", "tags":[["t","rust"]]});
/// assert!(matches_filter(&event, &json!({"kinds":[1],"authors":["abc"],"#t":["rust"]})));
/// ```
pub fn matches_filter(event: &Value, filter: &Value) -> bool {
    let Some(fields) = filter.as_object() else {
        return false;
    };
    event.is_object()
        && fields.iter().all(|(key, value)| match key.as_str() {
            "ids" => matches_prefix(&event["id"], value),
            "authors" => matches_prefix(&event["pubkey"], value),
            "kinds" => value
                .as_array()
                .is_some_and(|kinds| kinds.contains(&event["kind"])),
            "since" => event["created_at"]
                .as_i64()
                .zip(value.as_i64())
                .is_some_and(|(t, start)| t >= start),
            "until" => event["created_at"]
                .as_i64()
                .zip(value.as_i64())
                .is_some_and(|(t, end)| t <= end),
            _ => key
                .strip_prefix('#')
                .is_none_or(|tag| matches_tag(&event["tags"], tag, value)),
        })
}

fn matches_prefix(field: &Value, prefixes: &Value) -> bool {
    let (Some(text), Some(prefixes)) = (field.as_str(), prefixes.as_array()) else {
        return false;
    };
    prefixes
        .iter()
        .filter_map(Value::as_str)
        .any(|p| text.starts_with(p))
}

fn matches_tag(tags: &Value, key: &str, values: &Value) -> bool {
    let (Some(tags), Some(values)) = (tags.as_array(), values.as_array()) else {
        return false;
    };
    tags.iter()
        .any(|tag| tag[0] == key && tag[1].is_string() && values.contains(&tag[1]))
}

/// Match one or more OR-combined filters. An empty list matches every event.
pub fn matches_any_filter(event: &Value, filters: &[Value]) -> bool {
    filters.is_empty() || filters.iter().any(|filter| matches_filter(event, filter))
}

/// Shell-local kinds in the half-open interval 29000–30000 never require network selection.
pub fn is_shell_kind_query(filters: &[Value]) -> bool {
    !filters.is_empty()
        && filters.iter().all(|filter| {
            filter["kinds"].as_array().is_some_and(|kinds| {
                kinds
                    .iter()
                    .all(|kind| kind.as_u64().is_some_and(|n| (29000..30000).contains(&n)))
            })
        })
}

/// Snapshot of the Nostr filters registered for one window.
#[derive(Clone, Debug, PartialEq)]
pub struct SubscriptionEntry {
    /// Trusted host-assigned window identifier.
    pub window_id: String,
    /// NAP-RELAY identifier scoped to this window.
    pub sub_id: String,
    /// OR-combined filter list, captured at registration time.
    pub filters: Vec<Value>,
}

pub(super) type Key = (String, String);

pub(super) fn key(window_id: &str, sub_id: &str) -> Key {
    (window_id.to_owned(), sub_id.to_owned())
}

pub(super) fn local_recipient(event: &Value) -> Option<&str> {
    event["tags"]
        .as_array()
        .and_then(|tags| tags.iter().find(|tag| tag[0] == "p"))
        .and_then(|tag| tag[1].as_str())
        .filter(|value| !value.is_empty())
}

/// In-memory ring buffer and local subscription registry.
///
/// The caller supplies live recipient authorization on each delivery. Tuple
/// keys distinguish `("a:b", "c")` from `("a", "b:c")`.
pub struct EventBuffer {
    events: VecDeque<Value>,
    limit: usize,
    subscriptions: BTreeMap<Key, SubscriptionEntry>,
}

impl Default for EventBuffer {
    fn default() -> Self {
        Self::new(RING_BUFFER_SIZE)
    }
}

/// Create a buffer with the web default or a host-selected size.
pub fn create_event_buffer(size: Option<usize>) -> EventBuffer {
    EventBuffer::new(size.unwrap_or(RING_BUFFER_SIZE))
}

impl EventBuffer {
    /// Create a ring with a strict limit. Zero disables replay, while live delivery continues.
    pub fn new(limit: usize) -> Self {
        Self {
            events: VecDeque::new(),
            limit,
            subscriptions: BTreeMap::new(),
        }
    }

    /// Apply a new limit immediately, retaining the newest events.
    pub fn set_buffer_size(&mut self, limit: usize) {
        self.limit = limit;
        self.events.drain(..self.events.len().saturating_sub(limit));
    }

    /// Install or replace the subscription with this pair of identifiers.
    pub fn subscribe(&mut self, window_id: &str, sub_id: &str, filters: Vec<Value>) {
        self.subscriptions.insert(
            key(window_id, sub_id),
            SubscriptionEntry {
                window_id: window_id.to_owned(),
                sub_id: sub_id.to_owned(),
                filters,
            },
        );
    }

    /// Remove one live registration. Repeated closes are harmless.
    pub fn close(&mut self, window_id: &str, sub_id: &str) {
        self.subscriptions.remove(&key(window_id, sub_id));
    }

    /// View the subscription map, keyed by window and subscription ID.
    pub fn get_subscriptions(&self) -> &BTreeMap<(String, String), SubscriptionEntry> {
        &self.subscriptions
    }

    /// Read the retained events in delivery order.
    pub fn get_buffered_events(&self) -> &VecDeque<Value> {
        &self.events
    }

    /// Remove retained events while keeping active subscriptions.
    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// Store the raw event once, including events with no live recipients.
    pub fn push(&mut self, event: Value) {
        if self.limit == 0 {
            return;
        }
        if self.events.len() >= self.limit {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    /// Store an event and return authorized envelopes for matching recipients.
    ///
    /// The predicate receives the registration and first `p` tag value, if any.
    /// Hosts should compare a present target to the registered recipient key.
    pub fn buffer_and_deliver(
        &mut self,
        event: Value,
        sender_id: Option<&str>,
        authorize: impl FnMut(&SubscriptionEntry, Option<&str>) -> bool,
    ) -> Vec<(String, Value)> {
        let deliveries = self.deliver_to_subscriptions(&event, sender_id, authorize);
        self.push(event);
        deliveries
    }

    /// Route an event without buffering. Local echoes skip the publishing window.
    ///
    /// The web buffer emits internal NIP-01 arrays. At this boundary the Rust
    /// host always gets NIP-5D envelopes ready for the verified port.
    pub fn deliver_to_subscriptions(
        &self,
        event: &Value,
        sender_id: Option<&str>,
        mut authorize: impl FnMut(&SubscriptionEntry, Option<&str>) -> bool,
    ) -> Vec<(String, Value)> {
        let target = local_recipient(event);
        self.subscriptions
            .values()
            .filter(|sub| sender_id != Some(&sub.window_id) && authorize(sub, target))
            .filter(|sub| matches_any_filter(event, &sub.filters))
            .map(|sub| {
                let result = create_relay_event_result(event.clone(), None);
                let message = json!({"type": "relay.event", "subId": sub.sub_id, "result": result});
                (sub.window_id.clone(), message)
            })
            .collect()
    }
}
