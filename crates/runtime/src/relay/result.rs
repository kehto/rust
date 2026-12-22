use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Optional delivery metadata, separate from the signed event.
///
/// Resource records belong to NAP-RESOURCE. A host that opts in must apply its
/// fetch, quota, MIME sniffing and SVG rasterization policy before attaching them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEventSidecar {
    /// Pre-resolved NAP-RESOURCE records in wire form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Value>,
    /// Advisory observations. These never choose a network destination.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relay_hints: Vec<String>,
}

/// A relay read result for subscriptions and queries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RelayEventResult {
    /// The event body, without added relay metadata.
    pub event: Value,
    /// Optional observations and policy-approved resource records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<RelayEventSidecar>,
}

/// An envelope received from a relay service before normalization.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct RelayEventCarrier {
    /// Canonical NAP-RELAY read result.
    pub result: Option<Value>,
    /// Legacy service field. New services should emit `result.event`.
    pub event: Option<Value>,
    /// Legacy delivery metadata. Use `result.sidecar`.
    pub sidecar: Option<Value>,
    /// Legacy resource records. Use `result.sidecar.resources`.
    pub resources: Option<Value>,
    /// Legacy single observation. Use `result.sidecar.relayHints`.
    pub relay: Option<String>,
}

fn normalized_sidecar(value: &Value) -> Option<Value> {
    let mut sidecar = Map::new();
    if let Some(resources) = value["resources"].as_array().filter(|v| !v.is_empty()) {
        sidecar.insert("resources".into(), Value::Array(resources.clone()));
    }
    if let Some(hints) = value["relayHints"].as_array() {
        let mut seen = HashSet::new();
        let hints: Vec<_> = hints
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty() && seen.insert(*s))
            .collect();
        if !hints.is_empty() {
            sidecar.insert("relayHints".into(), json!(hints));
        }
    }
    (!sidecar.is_empty()).then_some(Value::Object(sidecar))
}

/// Build a read result, dropping empty metadata and repeated observations.
///
/// ```
/// use kehto_runtime::create_relay_event_result;
/// use serde_json::json;
/// let event = json!({"kind": 1});
/// let read = create_relay_event_result(event.clone(), Some(json!({"relayHints": []})));
/// assert_eq!(read, json!({"event": event}));
/// ```
pub fn create_relay_event_result(event: Value, sidecar: Option<Value>) -> Value {
    let mut result = json!({});
    result["event"] = event;
    if let Some(sidecar) = sidecar.as_ref().and_then(normalized_sidecar) {
        result["sidecar"] = sidecar;
    }
    result
}

/// Attach the relay URLs that observed an event. Empty hints are omitted.
pub fn create_relay_event_result_with_hints(event: Value, relay_hints: &[String]) -> Value {
    let sidecar = (!relay_hints.is_empty()).then(|| json!({"relayHints": relay_hints}));
    create_relay_event_result(event, sidecar)
}

/// Normalize a service envelope into a NAP-RELAY result.
///
/// `result.event` takes precedence. The runtime reports legacy input at the
/// service boundary so this conversion remains pure. Emit only `result` in
/// new services. Sidecar metadata is never merged into the raw event.
pub fn relay_event_result_from_carrier(carrier: &Value) -> Option<Value> {
    let result = &carrier["result"];
    if result["event"].is_object() {
        return Some(create_relay_event_result(
            result["event"].clone(),
            result.get("sidecar").cloned(),
        ));
    }
    let event = carrier.get("event").filter(|event| event.is_object())?;
    let mut sidecar = normalized_sidecar(&carrier["sidecar"])
        .unwrap_or_else(|| json!({"resources": carrier["resources"]}));
    if let Some(relay) = carrier["relay"].as_str().filter(|s| !s.is_empty()) {
        sidecar["relayHints"] = json!([relay]);
    }
    Some(create_relay_event_result(event.clone(), Some(sidecar)))
}
