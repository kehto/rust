//! NAP-NAVIGATION draft #126. Each history belongs to a single live window.
//! Like the Web mock, traversal returns an invocation for the test host to
//! replay to that endpoint. It never routes through the default intent handler.

use crate::{
    MockOptions, MockRouteContext, MockService,
    domains::increment,
    handler::Engine,
    store::{items, strings, text},
};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Advertised invocations of the default navigation fixture.
pub static MOCK_NAVIGATION_CONVENTIONS: LazyLock<Vec<Value>> =
    LazyLock::new(|| items(&super::super::INITIAL["navigation"]["conventions"]).to_vec());

/// Serialize a JSON value with deterministic key order, including nested maps.
/// The key comparison follows Web's UTF-16 ordering.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Array(values) => {
            let entries = values
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",");
            format!("[{entries}]")
        }
        Value::Object(object) => {
            let mut keys = object.keys().collect::<Vec<_>>();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let fields = keys
                .into_iter()
                .map(|key| format!("{}:{}", json!(key), canonical_json(&object[key])))
                .collect::<Vec<_>>()
                .join(",");
            format!("{{{fields}}}")
        }
        _ => value.to_string(),
    }
}

fn instance<'a>(state: &'a mut Value, window: &str) -> &'a mut Value {
    state["instances"]
        .as_object_mut()
        .expect("navigation histories")
        .entry(window)
        .or_insert_with(|| {
            json!({
                "entries":[], "index":null, "reportRevision":null, "status":"unreported",
                "observedRevision":0, "visits":0,
            })
        })
}

fn view(history: &Value) -> Value {
    json!({
        "entries":history["entries"], "index":history["index"],
        "reportRevision":history["reportRevision"], "status":history["status"],
    })
}

fn invalid(message: &str) -> Value {
    json!({"code":"invalid", "message":message})
}

fn revision(report: &Value) -> Option<u64> {
    report["revision"].as_u64().filter(|n| *n > 0)
}

fn validate(report: &Value, conventions: &[Value]) -> Result<(), Value> {
    let Some(fields) = report.as_object() else {
        return Err(invalid("report must be a map"));
    };
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "revision" | "location" | "mode"))
    {
        return Err(invalid("unknown report field"));
    }
    if revision(report).is_none() {
        return Err(invalid("revision must be a positive integer"));
    }
    if let Some(mode) = report.get("mode") {
        if mode != "push" && mode != "replace" {
            return Err(invalid("mode must be push or replace"));
        }
        if report.get("location") == Some(&Value::Null) {
            return Err(invalid("mode with a null location"));
        }
    }
    if report.get("location") == Some(&Value::Null) {
        return Ok(());
    }
    let location = &report["location"];
    let Some(fields) = location.as_object() else {
        return Err(invalid("location must be a map"));
    };
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "convention" | "payload" | "title"))
    {
        return Err(invalid("unknown location field"));
    }
    let convention = text(&location["convention"]);
    if convention.is_empty() || convention.contains(['?', '#']) {
        return Err(invalid(
            "convention must be a queryless, fragment-free identity",
        ));
    }
    let payload = location.get("payload");
    if payload.is_some_and(|p| !p.is_object()) {
        return Err(invalid("payload must be a map of JSON values"));
    }
    if location
        .get("title")
        .is_some_and(|title| !title.is_string())
    {
        return Err(invalid("title must be text"));
    }
    let mut known = false;
    for contract in conventions.iter().filter(|c| c["convention"] == convention) {
        known = true;
        // A single advertisement must authorize the entire payload.
        if payload.and_then(Value::as_object).is_none_or(|fields| {
            fields
                .keys()
                .all(|key| strings(&contract["parameters"]).any(|p| p == key))
        }) {
            return Ok(());
        }
    }
    let message = if known {
        "unadvertised parameter name"
    } else {
        "unadvertised convention"
    };
    Err(json!({"code":"unsupported", "message":message}))
}

fn same_invocation(a: &Value, b: &Value) -> bool {
    // PR #126 distinguishes an absent payload from {} even though Web's
    // mock currently coalesces them. Titles are presentation-only.
    a["convention"] == b["convention"] && a.get("payload") == b.get("payload")
}

fn end_pending(history: &mut Value) {
    history
        .as_object_mut()
        .expect("navigation history")
        .remove("pending");
    if !history["reportRevision"].is_null() {
        history["status"] = json!("uncertain");
    }
}

fn limit(options: &MockOptions, key: &str, fallback: u64) -> u64 {
    options
        .overrides
        .get("navigation")
        .and_then(|v| v[key].as_u64())
        .unwrap_or(fallback)
}

fn apply(history: &mut Value, report: &Value, options: &MockOptions) -> Result<(), Value> {
    let location = &report["location"];
    if location.is_null() {
        history["index"] = Value::Null;
        return Ok(());
    }
    // Preserve the Web mock's UTF-16 string-length limit.
    if canonical_json(location).encode_utf16().count() as u64
        > limit(options, "maxLocationBytes", 4096)
    {
        return Err(json!({"code":"limit", "message":"location too large"}));
    }
    let entries = items(&history["entries"]);
    let selected = history["index"].as_u64().map(|n| n as usize);
    let target = entries.iter().position(|entry| {
        entry["id"] == history["pending"]["entryId"]
            && same_invocation(&entry["location"], location)
    });
    let replace = selected.filter(|&index| {
        report["mode"] == "replace" || same_invocation(&entries[index]["location"], location)
    });
    if let Some(index) = target.or(replace) {
        history["entries"][index]["location"] = location.clone();
        history["index"] = json!(index);
        return Ok(());
    }
    if entries.len() as u64 >= limit(options, "maxEntries", 50) {
        return Err(json!({"code":"limit", "message":"history capacity exceeded"}));
    }
    let id = increment(&mut history["visits"]);
    let entries = history["entries"].as_array_mut().expect("visit list");
    if let Some(index) = selected {
        entries.truncate(index + 1);
    }
    entries.push(json!({"id":format!("visit-{id}"), "location":location}));
    history["index"] = json!(entries.len() - 1);
    Ok(())
}

fn process(
    history: &mut Value,
    report: &Value,
    valid: Result<(), Value>,
    options: &MockOptions,
) -> Result<(), Value> {
    let Some(number) = revision(report) else {
        return valid;
    };
    let canonical = canonical_json(report);
    if history["reportRevision"] == number {
        if history["lastAccepted"] == canonical {
            return Ok(());
        }
        return Err(invalid("changed content at the accepted revision"));
    }
    if number <= history["observedRevision"].as_u64().unwrap_or_default() {
        return Err(json!({"code":"stale"}));
    }
    // Rejected revisions still advance the high-water mark.
    history["observedRevision"] = json!(number);
    valid?;
    apply(history, report, options)?;
    history
        .as_object_mut()
        .expect("navigation history")
        .remove("pending");
    history["reportRevision"] = json!(number);
    history["lastAccepted"] = json!(canonical);
    history["status"] = json!("current");
    Ok(())
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let report = &c.message["report"];
    let valid = validate(report, items(&state["conventions"]));
    let history = instance(state, c.window_id);
    if c.route == "navigation.report"
        && let Err(error) = process(history, report, valid, c.options)
    {
        if error["code"] != "stale" {
            end_pending(history);
        }
        return c.reply(json!({"result":{"ok":false, "view":view(history), "error":error}}));
    }
    c.reply(json!({"result":{"ok":true, "view":view(history)}}));
}

pub(super) fn advance_clock(engine: &mut Engine) {
    for history in engine.data["instances"]
        .as_object_mut()
        .expect("navigation histories")
        .values_mut()
    {
        if history["pending"]["expiresAt"]
            .as_u64()
            .is_some_and(|time| time <= engine.now_ms)
        {
            end_pending(history);
        }
    }
}

impl MockService {
    /// Read one window's navigation view without exposing other instances or pending targets.
    pub fn view(&self, window: &str) -> Option<Value> {
        (self.domain() == "navigation").then(|| view(instance(&mut self.mock.lock().data, window)))
    }

    /// Begin a revisit of the preceding visit. The next report confirms the actual position.
    pub fn back(&self, window: &str) -> Option<Value> {
        self.traverse(window, None, -1)
    }

    /// Begin a revisit of the following visit.
    pub fn forward(&self, window: &str) -> Option<Value> {
        self.traverse(window, None, 1)
    }

    /// Return the retained invocation to replay to this exact instance. No
    /// position changes until a newer accepted report. A pending attempt
    /// expires after 30 seconds on the mock clock or `revisitTimeoutMs`.
    pub fn revisit(&self, window: &str, entry_id: &str) -> Option<Value> {
        self.traverse(window, Some(entry_id), 0)
    }

    fn traverse(&self, window: &str, entry_id: Option<&str>, offset: isize) -> Option<Value> {
        if self.domain() != "navigation" {
            return None;
        }
        let mut engine = self.mock.lock();
        let expires_at =
            engine
                .now_ms
                .saturating_add(limit(&engine.options, "revisitTimeoutMs", 30_000));
        let history = instance(&mut engine.data, window);
        if history["status"] != "current" {
            return None;
        }
        let entries = items(&history["entries"]);
        let target = match entry_id {
            Some(id) => entries.iter().position(|entry| entry["id"] == id)?,
            None => (history["index"].as_u64()? as usize).checked_add_signed(offset)?,
        };
        if history["index"] == target {
            return None;
        }
        let entry = entries.get(target)?;
        let mut invocation = entry["location"].clone();
        invocation
            .as_object_mut()
            .expect("accepted location")
            .remove("title");
        history["pending"] = json!({
            "entryId":entry["id"], "revision":history["observedRevision"], "expiresAt":expires_at,
        });
        history["status"] = json!("pending");
        Some(invocation)
    }

    /// End a pending revisit without replaying it or moving the cursor.
    pub fn timeout_revisit(&self, window: &str) {
        if self.domain() == "navigation" {
            let mut engine = self.mock.lock();
            let history = instance(&mut engine.data, window);
            if history["pending"].is_object() {
                end_pending(history);
            }
        }
    }
}
