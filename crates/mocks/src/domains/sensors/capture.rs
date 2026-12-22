//! NAP-CAPTURE fixture. Consent is a configured decision, IDs are deterministic
//! and the bytes are a seeded placeholder. This never activates a microphone.
//! Preserve the reference Uint8Array as a JSON byte sequence for inspection.

use super::{push_event, select_capture_mime_type};
use crate::{
    MockRouteContext, MockService, create_seeded_rng,
    handler::Engine,
    hash_label,
    store::{items, strings, text},
};
use serde_json::{Value, json};

const MAGIC: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];
const BYTES_PER_MS: u64 = 6;
const MAX_SLOTS: usize = 16;
// Even a full-length default recording fits in the aggregate fixture budget.
const RETAINED_BYTES: u64 = 4 * 1024 * 1024;
const PROMPTS_PER_MINUTE: usize = 20;

pub(super) fn configure(state: &mut Value, options: &Value) {
    let info = &options["info"];
    if info["mimeTypes"]
        .as_array()
        .is_some_and(|v| v.iter().all(Value::is_string))
    {
        state["info"]["mimeTypes"] = info["mimeTypes"].clone();
    }
    for key in ["maxDurationMs", "maxBytes", "retentionMs"] {
        if let Some(value) = info[key].as_u64().filter(|n| *n > 0) {
            state["info"][key] = json!(value);
        }
    }
}

fn captures(state: &Value) -> &serde_json::Map<String, Value> {
    state["captures"].as_object().expect("capture registry")
}

fn remove(state: &mut Value, id: &str) {
    state["captures"]
        .as_object_mut()
        .expect("capture registry")
        .remove(id);
}

fn limit(state: &Value, key: &str) -> u64 {
    state["info"][key].as_u64().expect("positive capture limit")
}

fn error(c: &mut MockRouteContext<'_>, code: &str) {
    c.reply(json!({"error":{"code":code}}));
}

fn prompt(state: &mut Value, identity: &str, now: u64) -> bool {
    if !state["prompts"].is_object() {
        state["prompts"] = json!({});
    }
    let prompts = state["prompts"].as_object_mut().expect("prompt ledger");
    prompts.retain(|_, times| {
        let times = times.as_array_mut().expect("prompt timestamps");
        times.retain(|t| now.saturating_sub(t.as_u64().expect("prompt time")) < 60_000);
        !times.is_empty()
    });
    let times = prompts
        .entry(identity)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .expect("prompt timestamps");
    if times.len() >= PROMPTS_PER_MINUTE {
        return false;
    }
    times.push(json!(now));
    true
}

fn start(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let request = &c.message["request"];
    if !request.is_object() || request.get("mimeTypes").is_some_and(|v| !v.is_array()) {
        return error(c, "invalid-request");
    }
    if request["source"] != "microphone" {
        return error(
            c,
            if request["source"].is_string() {
                "unsupported-source"
            } else {
                "invalid-request"
            },
        );
    }
    let formats = &request["mimeTypes"];
    if !items(formats).iter().all(Value::is_string) {
        return error(c, "invalid-request");
    }
    let advertised = strings(&state["info"]["mimeTypes"]).collect::<Vec<_>>();
    let requested = strings(formats).collect::<Vec<_>>();
    let mime = match select_capture_mime_type(&advertised, &requested) {
        Ok(Some(mime)) => mime.to_owned(),
        Ok(None) => return error(c, "unsupported-format"),
        Err(message) => {
            return c.reply(json!({"error":{"code":"invalid-request","message":message}}));
        }
    };
    // A standalone mock treats each window as an independent test identity.
    // Attached handlers share a policy slot across the verified manifest.
    let identity = c
        .runtime()
        .and_then(|r| r.resolve_manifest_key(c.window_id))
        .map_or_else(
            || format!("window:{}", c.window_id),
            |key| format!("manifest:{key}"),
        );
    if captures(state).len() >= MAX_SLOTS
        || captures(state).values().any(|r| r["identity"] == identity)
    {
        return error(c, "busy");
    }
    if !prompt(state, &identity, c.now_ms) {
        return error(c, "policy-denied");
    }
    let options = c.options.overrides.get("capture");
    if options.is_some_and(|o| o["permission"] == "denied") {
        return error(c, "permission-denied");
    }
    if options.is_some_and(|o| o["consent"] == "deny") {
        return error(c, "user-cancelled");
    }
    let counter = super::super::increment(&mut state["counter"]);
    let id = format!("capture-{counter}");
    state["captures"][&id] = json!({
        "windowId":c.window_id,"identity":identity,"mimeType":mime,"startedAt":c.now_ms,
        "status":{"captureId":id,"state":"recording"}
    });
    let info = &state["info"];
    c.reply(json!({"session":{
        "captureId":id,"source":"microphone","mimeType":mime,
        "maxDurationMs":info["maxDurationMs"], "maxBytes":info["maxBytes"], "retentionMs":info["retentionMs"]
    }}));
}

enum End {
    Complete(&'static str),
    Cancel(&'static str),
    LostDevice,
}

fn complete(state: &Value, id: &str, now: u64, reason: &str) -> Value {
    let record = &state["captures"][id];
    let elapsed = now.saturating_sub(record["startedAt"].as_u64().expect("capture start"));
    let duration = elapsed.min(limit(state, "maxDurationMs"));
    let wanted = duration
        .saturating_mul(BYTES_PER_MS)
        .max(1)
        .saturating_add(MAGIC.len() as u64);
    let size = wanted.min(limit(state, "maxBytes"));
    let retained: u64 = captures(state)
        .values()
        .filter_map(|r| r["status"]["artifact"]["size"].as_u64())
        .sum();
    if size <= MAGIC.len() as u64 || size > RETAINED_BYTES - retained {
        return json!({"state":"failed","error":{"code":"quota-exceeded"}});
    }
    let truncated = reason == "limit" || duration < elapsed || size < wanted;
    let mut rng = create_seeded_rng(hash_label(&format!("capture:{id}")));
    let bytes = MAGIC
        .into_iter()
        .chain((MAGIC.len()..size as usize).map(|_| rng.int(256) as u8));
    let mut status = json!({"state":"completed","artifact":{
        "captureId":id,"durationMs":duration,"size":size,"mimeType":record["mimeType"],
        "truncated":truncated,"reason":if truncated {"limit"} else {reason}
    }});
    status["artifact"]["data"] = Value::Array(bytes.map(Value::from).collect());
    status
}

// A single terminal commit owns both the retained state and the advisory push.
// Later attempts observe the retained result and cannot send a second event.
fn commit(state: &mut Value, id: &str, now: u64, end: End) -> Option<Value> {
    if state["captures"][id]["status"]["state"] != "recording" {
        return None;
    }
    let mut status = match end {
        End::Complete(reason) => complete(state, id, now, reason),
        End::Cancel(reason) => json!({"state":"cancelled","reason":reason}),
        End::LostDevice => {
            json!({"state":"failed","error":{"code":"device-unavailable","message":"microphone lost"}})
        }
    };
    status["captureId"] = json!(id);
    status["expiresAt"] = json!(now.saturating_add(limit(state, "retentionMs")));
    let mut event = json!({"captureId":id,"state":status["state"]});
    for key in ["reason", "error"] {
        if let Some(value) = status.get(key) {
            event[key] = value.clone();
        }
    }
    state["captures"][id]["status"] = status;
    Some(json!({"type":"capture.changed","event":event}))
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    match c.route {
        "capture.info" => return c.reply(json!({"info":state["info"]})),
        "capture.start" => return start(c, state),
        _ => {}
    }
    let id = text(&c.message["captureId"]);
    if state["captures"][id]["windowId"] != c.window_id {
        return error(c, "capture-not-found");
    }
    let recording = state["captures"][id]["status"]["state"] == "recording";
    if c.route == "capture.release" {
        if recording {
            return error(c, "invalid-state");
        }
        remove(state, id);
        return c.reply(json!({"captureId":id}));
    }
    let end = match c.route {
        "capture.stop" => Some(End::Complete("requested")),
        "capture.cancel" => Some(End::Cancel("requested")),
        _ => None,
    };
    if let Some(end) = end
        && let Some(message) = commit(state, id, c.now_ms, end)
    {
        push_event(c, message);
    }
    let status = &state["captures"][id]["status"];
    if c.route != "capture.stop" {
        c.reply(json!({"status":status}));
    } else if let Some(artifact) = status.get("artifact") {
        c.reply(json!({"artifact":artifact}));
    } else if recording {
        c.reply(json!({"error":status["error"]}));
    } else {
        error(c, "invalid-state");
    }
}

fn finish(e: &mut Engine, id: &str, now: u64, end: End) {
    if let Some(message) = commit(&mut e.data, id, now, end) {
        e.mailbox
            .push(text(&e.data["captures"][id]["windowId"]), message);
    }
}

pub(super) fn advance(e: &mut Engine) {
    let bytes = limit(&e.data, "maxBytes").saturating_sub(MAGIC.len() as u64);
    let bound = limit(&e.data, "maxDurationMs").min(bytes.div_ceil(BYTES_PER_MS).max(1));
    let mut deadlines = Vec::new();
    for (id, record) in captures(&e.data) {
        let due = record["startedAt"]
            .as_u64()
            .expect("capture start")
            .saturating_add(bound);
        if record["status"]["state"] == "recording" && due <= e.now_ms {
            deadlines.push((due, id.clone()));
        }
    }
    deadlines.sort();
    for (due, id) in deadlines {
        finish(e, &id, due, End::Complete("limit"));
    }
    let captures = e.data["captures"]
        .as_object_mut()
        .expect("capture registry");
    captures.retain(|_, r| {
        r["status"]["expiresAt"]
            .as_u64()
            .is_none_or(|t| t > e.now_ms)
    });
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["captures"]
        .as_object_mut()
        .expect("capture registry")
        .retain(|_, r| r["windowId"] != window);
}

pub(super) fn revoke(e: &mut Engine, window: &str) {
    let active = captures(&e.data)
        .iter()
        .find(|(_, r)| r["windowId"] == window)
        .map(|(id, _)| id.clone());
    if let Some(id) = active {
        finish(e, &id, e.now_ms, End::Cancel("revoked"));
    }
}

impl MockService {
    fn capture_end(&self, id: &str, end: End) {
        if self.domain() == "capture" {
            let mut e = self.mock.lock();
            let now = e.now_ms;
            finish(&mut e, id, now, end);
        }
    }

    /// Simulate a trusted Stop. The artifact contains deterministic placeholder
    /// bytes in a JSON array. It is suitable for testing delivery and retention.
    pub fn capture_user_stop(&self, id: &str) {
        self.capture_end(id, End::Complete("user"));
    }

    /// Discard a recording or erase a retained terminal capture.
    pub fn capture_user_discard(&self, id: &str) {
        if self.domain() != "capture" {
            return;
        }
        let mut e = self.mock.lock();
        if e.data["captures"][id]["status"]["state"] == "recording" {
            let now = e.now_ms;
            finish(&mut e, id, now, End::Cancel("user"));
        } else {
            remove(&mut e.data, id);
        }
    }

    /// Simulate microphone loss before the recording completes.
    pub fn capture_lose_device(&self, id: &str) {
        self.capture_end(id, End::LostDevice);
    }

    /// Simulate expiry of a retained capture. Active recordings continue.
    pub fn capture_expire(&self, id: &str) {
        if self.domain() != "capture" {
            return;
        }
        let mut e = self.mock.lock();
        if e.data["captures"][id]["status"]["state"] != "recording" {
            remove(&mut e.data, id);
        }
    }
}
