//! Simulated devices use synthetic handles scoped to the requesting window.
//! Only the test controls can inject data into someone else's session.

mod ble;
mod display;
mod gamepad;
mod serial;
mod webrtc;

use crate::{
    MockOptions, MockRouteContext, MockService,
    domains::increment,
    handler::{Engine, Mailbox},
    store::{items, text},
};
use serde_json::{Value, json};

pub use ble::canonical_ble_uuid;
pub use gamepad::standard_gamepad;
pub use serial::mock_serial_echo;
pub use webrtc::mock_canonical_base64_length;

pub(crate) fn configure(domain: &str, state: &mut Value, overrides: &Value) {
    match domain {
        "serial" if overrides["ports"].is_array() => state["ports"] = overrides["ports"].clone(),
        "ble" if overrides["device"].is_object() => {
            ble::configure(&mut state["device"], &overrides["device"])
        }
        "display" => display::configure(state, overrides),
        "gamepad" => gamepad::configure(state, overrides),
        _ => {}
    }
}

fn options<'a>(config: &'a MockOptions, domain: &str) -> &'a Value {
    config.overrides.get(domain).unwrap_or(&Value::Null)
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let domain = c.route.split('.').next().expect("nonempty route");
    if domain == "gamepad" {
        return gamepad::handle(c, state);
    }
    if !c.message["id"].is_string() {
        return;
    }
    match domain {
        "display" => display::handle(c, state),
        "webrtc" => webrtc::handle(c, state),
        _ => session_request(domain, c, state),
    }
}

// NAP-SERIAL #61 and NAP-BLE #62 scope handles to their owner. A guessed
// sequential fixture id must behave exactly like a missing one.
fn session_request(domain: &str, c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route.ends_with(".open") {
        if domain == "serial" {
            serial::open(c, state);
        } else {
            ble::open(c, state);
        }
        return;
    }
    let id = text(&c.message["sessionId"]);
    if state["sessions"][id]["windowId"] != c.window_id {
        return c.fail("session not found");
    }
    if c.route.ends_with(".close") {
        c.reply(json!({}));
        if let Some(message) = close(
            domain,
            &mut state["sessions"][id],
            c.message["reason"].as_str(),
        ) {
            c.push(message);
        }
    } else if state["sessions"][id]["state"] != "open" {
        c.fail("session not found");
    } else if domain == "serial" {
        serial::write(c, &mut state["sessions"][id]);
    } else {
        ble::attribute(c, state, id);
    }
}

// A web Map iterates in insertion order. JSON object keys may be sorted, so
// keep explicit order for session teardown, peer pairing and pad snapshots.
fn ordered_ids(state: &Value) -> Vec<String> {
    crate::store::strings(&state["_order"])
        .map(str::to_owned)
        .collect()
}

fn remember_id(state: &mut Value, id: &str) {
    if state.get("_order").is_none() {
        state["_order"] = json!([]);
    }
    state["_order"]
        .as_array_mut()
        .expect("device insertion order")
        .push(json!(id));
}

fn forget_removed(state: &mut Value, table: &str) {
    let mut ids = ordered_ids(state);
    ids.retain(|id| state[table].get(id).is_some());
    state["_order"] = json!(ids);
}

fn create_session(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    domain: &str,
    mut record: Value,
) -> String {
    let id = format!("{domain}-{}", state["nextSession"]);
    increment(&mut state["nextSession"]);
    record["id"] = json!(id);
    record["state"] = json!("open");
    record["windowId"] = json!(c.window_id);
    record["writes"] = json!([]);
    if let Some(label) = c.message["request"]["label"].as_str() {
        record["label"] = json!(label);
    }
    remember_id(state, &id);
    state["sessions"][&id] = record;
    id
}

fn bytes(data: &Value) -> Option<Vec<u8>> {
    data.as_array()?
        .iter()
        .map(|n| u8::try_from(n.as_u64()?).ok())
        .collect()
}

fn close(domain: &str, record: &mut Value, reason: Option<&str>) -> Option<Value> {
    if record["state"] != "open" {
        return None;
    }
    record["state"] = json!("closed");
    if domain == "ble" {
        record["subscriptions"] = json!([]);
    }
    let mut event = json!({"type":"closed","sessionId":record["id"]});
    if let Some(reason) = reason {
        event["reason"] = json!(reason);
    }
    Some(json!({"type":format!("{domain}.event"),"event":event}))
}

fn disconnect(service: &MockService, domain: &str, id: &str, reason: Option<&str>) -> bool {
    if service.domain() != domain {
        return false;
    }
    let mut e = service.mock.lock();
    let Some(record) = e.data["sessions"].get_mut(id) else {
        return false;
    };
    let Some(message) = close(
        domain,
        record,
        Some(reason.unwrap_or("device disconnected")),
    ) else {
        return false;
    };
    let window = text(&record["windowId"]).to_owned();
    e.mailbox.push(&window, message);
    true
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str, mailbox: &Mailbox) {
    match domain {
        "gamepad" => gamepad::unsubscribe(state, window),
        "webrtc" => webrtc::destroy(state, window, mailbox),
        "serial" | "ble" => {
            state["sessions"]
                .as_object_mut()
                .expect("device sessions map")
                .retain(|_, s| s["windowId"] != window);
            forget_removed(state, "sessions");
        }
        _ => {}
    }
}

pub(crate) fn revoke(domain: &str, e: &mut Engine, window: &str, capability: Option<&str>) {
    match domain {
        "serial" | "ble" if capability.is_none() => {
            e.cancel_pending(window);
            for id in ordered_ids(&e.data) {
                let record = &mut e.data["sessions"][&id];
                if record["windowId"] == window
                    && let Some(message) = close(domain, record, Some("permission denied"))
                {
                    e.mailbox.push(window, message);
                }
            }
        }
        "webrtc" if capability.is_none_or(|cap| cap.starts_with("webrtc")) => {
            e.cancel_pending(window);
            webrtc::revoke(&mut e.data, window, &e.mailbox)
        }
        "gamepad" if capability.is_none() => gamepad::unsubscribe(&mut e.data, window),
        "display" if capability.is_none() => e.cancel_pending(window),
        _ => {}
    }
}

pub(crate) use gamepad::advance;
pub(crate) use webrtc::on_due;
