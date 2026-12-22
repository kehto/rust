//! Operation inventory and request/push case data from the web reference.

use std::{collections::BTreeMap, sync::LazyLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Published sources for one outbound message discriminant.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InventoryOperation {
    /// Domain and operation separated by a period.
    #[serde(rename = "type")]
    pub message_type: String,
    /// The specification, comparison package, or both.
    pub sources: Vec<String>,
}

/// One advertised domain and its pinned comparison results.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DomainInventory {
    /// Property name in the injected namespace.
    pub domain: String,
    /// All inventoried messages sent to the runtime.
    pub operations: Vec<InventoryOperation>,
    /// Differences in operation names.
    pub drift: Vec<String>,
    /// Differences between the package fields and wire tables.
    pub findings: Vec<Value>,
    /// Cases where the specification's table and prose disagree.
    pub contradictions: Vec<Value>,
}

/// Copy one field of a previous response into a later request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FillSource {
    /// Earlier fixture id.
    pub case: String,
    /// Field path inside the correlated reply.
    pub path: Vec<String>,
}

/// Wire request and expected correlated response, in execution order.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationCase {
    /// Stable probe identifier.
    pub id: String,
    /// Input envelope, before resolving values from earlier replies.
    pub envelope: Value,
    /// Expected response type. `None` requires no correlated response.
    pub reply: Option<String>,
    /// Some negative probes require an explicit error.
    #[serde(default)]
    pub allow_error: bool,
    /// Bind host-assigned values from earlier operations.
    #[serde(default)]
    pub fill: BTreeMap<String, FillSource>,
    /// NAP assertion carried by the reference fixture.
    pub rule: Option<String>,
}

impl OperationCase {
    /// Discriminant of this outbound message.
    pub fn message_type(&self) -> &str {
        self.envelope["type"]
            .as_str()
            .expect("typed fixture request")
    }

    /// Effective semantic assertion. The Rust host extends the pinned
    /// request vectors with NAP-LISTS PR 68 checks on supported types,
    /// ordered additions and removals that preserve unrelated tags.
    pub fn semantic_rule(&self) -> Option<&str> {
        self.rule.as_deref().or(match self.id.as_str() {
            "lists/supported" => {
                Some("ListSupport declares a non-addressable mute list for pubkeys")
            }
            "lists/add" => Some("Adding by kind appends the requested public key exactly once"),
            "lists/remove" => Some("Removing by type preserves unrelated tags and content"),
            _ => None,
        })
    }

    /// Construct a new request without modifying the saved case.
    pub fn request(&self, replies: &BTreeMap<String, Value>) -> Value {
        let mut envelope = self.envelope.clone();
        for (field, source) in &self.fill {
            if let Some(reply) = replies.get(&source.case) {
                let value = source.path.iter().fold(reply, |data, key| &data[key]);
                envelope[field] = value.clone();
            }
        }
        envelope
    }
}

/// Host control that produces a deterministic event.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trigger {
    /// Named simulator action. Only the trusted host may invoke it.
    pub control: String,
    /// Input to the action.
    #[serde(default)]
    pub payload: Value,
}

/// One push assertion and any request lifecycle around it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PushCase {
    /// Stable push identifier.
    pub id: String,
    /// Expected inbound message discriminant.
    #[serde(rename = "type")]
    pub message_type: String,
    /// Request to send before the observation.
    pub subscribe: Option<String>,
    /// Optional backend action. Omitted for immediate snapshots.
    pub trigger: Option<Trigger>,
    /// Exact match required in addition to the message type.
    #[serde(default, rename = "match")]
    pub fields: BTreeMap<String, Value>,
    /// Optional teardown request, followed by another negative observation.
    pub unsubscribe: Option<String>,
    /// True for a broadcast owed to every eligible loaded endpoint.
    #[serde(default)]
    pub broadcast: bool,
    /// Cases to run after receiving the event.
    #[serde(default)]
    pub then: Vec<String>,
    /// Semantic rule from the pinned fixture.
    pub rule: Option<String>,
}

impl PushCase {
    pub(crate) fn uses(&self, id: &str) -> bool {
        self.subscribe.as_deref() == Some(id)
            || self.unsubscribe.as_deref() == Some(id)
            || self.then.iter().any(|name| name == id)
    }
}

fn lines<T: serde::de::DeserializeOwned>(data: &str) -> Vec<T> {
    data.lines()
        .map(|line| serde_json::from_str(line).expect("checked reference fixture"))
        .collect()
}

/// Supported NAPs and the exact operation inventories used by the comparison.
pub static INVENTORY: LazyLock<Vec<DomainInventory>> =
    LazyLock::new(|| lines(include_str!("../fixtures/inventory.jsonl")));

/// Probe requests, including setup and teardown for host events.
pub static CASES: LazyLock<Vec<OperationCase>> =
    LazyLock::new(|| lines(include_str!("../fixtures/requests.jsonl")));

/// Host-triggered events and immediate subscriber snapshots.
pub static PUSHES: LazyLock<Vec<PushCase>> =
    LazyLock::new(|| lines(include_str!("../fixtures/pushes.jsonl")));

/// Return all inventoried applet-to-host operations in a domain.
///
/// ```
/// use kehto_conformance::outbound_operations;
/// assert_eq!(outbound_operations("storage").len(), 4);
/// ```
pub fn outbound_operations(domain: &str) -> &'static [InventoryOperation] {
    INVENTORY
        .iter()
        .find(|row| row.domain == domain)
        .map_or(&[], |row| row.operations.as_slice())
}

pub(crate) fn domain_cases(domain: &str) -> impl Iterator<Item = &'static OperationCase> {
    CASES
        .iter()
        .filter(move |item| item.message_type().split('.').next() == Some(domain))
}

pub(crate) fn domain_pushes(domain: &str) -> impl Iterator<Item = &'static PushCase> {
    PUSHES
        .iter()
        .filter(move |item| item.message_type.split('.').next() == Some(domain))
}
