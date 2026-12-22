use super::{key, text};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn uuid(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || matches!(b, b'a'..=b'f')
                }
            })
    })
}

pub(super) fn operation(name: &str, q: &Value, r: &Value) -> bool {
    let binding = |normalized: &str| {
        r["actionId"] == q["action"]["id"]
            && r.get("binding")
                .is_none_or(|binding| !normalized.is_empty() && binding == normalized)
    };
    let session = &r["session"];
    let opened = text(&session["id"]) && session["state"] == "open";
    let rejected = text(&r["error"]) && r.get("session").is_none();
    match name {
        "keys/registerAction-unbound" | "keys/registerAction-reserved" => binding(""),
        "keys/registerAction-normalized" => binding("Alt+Shift+J"),
        "keys/registerAction-bound" => binding("Ctrl+Shift+K"),
        "media/session.create"
        | "media/session.create-shell"
        | "media/session.create-retire"
        | "media/session.create-command" => text(&r["sessionId"]) && r["owner"] == q["owner"],
        "media/session.create-missing-owner" | "media/session.create-shell-missing-source" => {
            text(&r["error"])
        }
        "serial/open" | "serial/open-for-event" => opened,
        "serial/write-invalid-data"
        | "serial/open-without-options"
        | "ble/open-accept-all-with-filters"
        | "ble/subscribe-with-descriptor"
        | "webrtc/open-unknown-scope"
        | "webrtc/send-unknown-session"
        | "webrtc/sendBytes-noncanonical" => rejected,
        "ble/open" | "ble/open-second" => opened && text(&session["device"]["id"]),
        "ble/services" => r["services"].as_array().is_some_and(|list| {
            list.iter().all(|service| {
                uuid(&service["uuid"])
                    && service["characteristics"]
                        .as_array()
                        .is_some_and(|chars| chars.iter().all(|item| uuid(&item["uuid"])))
            })
        }),
        "ble/read" => r["data"].as_array().is_some_and(|bytes| {
            bytes
                .iter()
                .all(|byte| byte.as_u64().is_some_and(|n| n <= 255))
        }),
        "ble/read-after-write" => r["data"] == json!([90]),
        "webrtc/open-direct" | "webrtc/open-lossy-room" => {
            text(&session["id"])
                && (opened || session["state"] == "connecting")
                && session["scope"] == q["request"]["scope"]
                && session["channel"] == q["request"]["channel"]
                && (name == "webrtc/open-direct"
                    || (session["ordered"].is_boolean() && session["maxRetransmits"].is_u64()))
        }
        "webrtc/sendBytes" => r.get("error").is_none() || r["error"] == "unsupported",
        _ => false,
    }
}

fn neutral(slot: &Value) -> bool {
    slot["timestamp"] == 0
        && slot["axes"]
            .as_array()
            .is_some_and(|axes| axes.iter().all(|n| n.as_f64() == Some(0.0)))
        && slot["buttons"].as_array().is_some_and(|buttons| {
            buttons.iter().all(|b| {
                b["pressed"] == false && b["touched"] == false && b["value"].as_f64() == Some(0.0)
            })
        })
}

fn gamepad(name: &str, event: &Value) -> bool {
    let focused = matches!(name, "gamepad/focus-live" | "gamepad/press-live");
    let Some(pads) = event["pads"].as_array() else {
        return false;
    };
    let matched = match name {
        "gamepad/focus-live" => pads
            .iter()
            .any(|p| p["timestamp"].as_f64().is_some_and(|value| value > 0.0)),
        "gamepad/press-live" => event["pads"][0]["buttons"][1]["value"].as_f64() == Some(1.0),
        "gamepad/disconnect-unfocused" => event["pads"][1].is_null(),
        "gamepad/connect-unfocused" => event["pads"][1].is_object(),
        "gamepad/subscribe-snapshot" | "gamepad/blur-neutral" => true,
        _ => false,
    };
    matched
        && event.get("id").is_none()
        && event["available"] == true
        && event["focused"] == focused
        && pads.iter().enumerate().all(|(index, pad)| {
            pad.is_null() || (pad["index"] == index && (focused || neutral(pad)))
        })
}

pub(super) fn push(
    case: &crate::PushCase,
    push: &Value,
    replies: &BTreeMap<String, Value>,
) -> bool {
    let name = case.id.as_str();
    let input = case
        .trigger
        .as_ref()
        .map_or(&Value::Null, |trigger| &trigger.payload);
    let prior = |id: &str| replies.get(id).unwrap_or(&Value::Null);
    let event = &push["event"];
    match name {
        "media/session-ended-policy" => {
            push["sessionId"] == prior("media/session.create-retire")["sessionId"]
                && text(&prior("media/session.create-after-retire")["sessionId"])
                && prior("media/session.create-after-retire")["sessionId"] != push["sessionId"]
        }
        "serial/event-data" => {
            event["type"] == "data"
                && event["sessionId"] == prior("serial/open-for-event")["session"]["id"]
                && event["data"].is_array()
                && event["data"] == input["data"]
        }
        "ble/event-notification" => {
            event["type"] == "notification"
                && event["sessionId"] == prior("ble/open")["session"]["id"]
                && event["data"].is_array()
                && event["data"] == input["data"]
                && event["target"] == super::super::runner::case("ble/subscribe").envelope["target"]
        }
        "webrtc/event-message" => {
            event["type"] == "message"
                && key(&event["from"])
                && event["from"] == prior("webrtc/open-direct")["session"]["scope"]["pubkey"]
                && event["payload"] == input["payload"]
                && event["sessionId"] == prior("webrtc/open-direct")["session"]["id"]
        }
        "webrtc/event-closed-on-revoke" => {
            event["type"] == "closed"
                && event["sessionId"] == prior("webrtc/open-revoked")["session"]["id"]
        }
        _ => gamepad(name, push),
    }
}
