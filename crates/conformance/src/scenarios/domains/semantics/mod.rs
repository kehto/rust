//! Independent predicates for every rule attached to a web fixture.
//! A new rule without a predicate fails closed.

mod cvm;
mod devices;
mod files;
mod lists;
mod social;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{OperationCase, PushCase};

fn text(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.is_empty())
}

fn key(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn colors(theme: &Value) -> bool {
    ["background", "text", "primary"]
        .iter()
        .all(|field| theme["colors"][field].is_string())
}

fn settings(theme: &str) -> Value {
    json!({"theme":theme, "refresh":15})
}

pub(super) fn operation(
    case: &OperationCase,
    request: &Value,
    response: &Value,
    replies: &BTreeMap<String, Value>,
) -> bool {
    let name = case.id.as_str();
    let result = |code: &str| response["ok"] == false && response["code"] == code;
    match name {
        "identity/getPublicKey" => key(&response["pubkey"]),
        "identity/getRelays" => response["relays"].is_object(),
        "identity/getProfile" => response
            .get("profile")
            .is_some_and(|v| v.is_null() || v.is_object()),
        "identity/getFollows" | "identity/getBlocked" | "identity/getMutes" => {
            response["pubkeys"].is_array()
        }
        "identity/getList" => response["entries"].is_array(),
        "identity/getZaps" => response["zaps"].is_array(),
        "identity/getBadges" => response["badges"].is_array(),
        "lists/supported" => lists::supported(response),
        "lists/add" | "lists/remove" => {
            lists::mutation(request, response, replies.get("lists/add"))
        }
        "storage/get" => response["value"] == "v1",
        "storage/keys" => response["keys"]
            .as_array()
            .is_some_and(|keys| keys.contains(&json!("conformance-key"))),
        "storage/get-removed" => response.get("value").is_some_and(Value::is_null),
        "inc/channel-open-unknown" => {
            text(&response["error"]) && response.get("channelId").is_none()
        }
        "theme/get" => colors(&response["theme"]),
        "config/registerSchema-pattern" => result("pattern-not-allowed"),
        "config/registerSchema-ref" => result("ref-not-allowed"),
        "config/registerSchema-too-deep" => result("schema-too-deep"),
        "config/registerSchema-secret-default" => result("secret-with-default"),
        "config/registerSchema" => response["ok"] == true,
        "config/get" => response["values"] == settings("dark"),
        "notify/permission.request" => response["granted"].is_boolean(),
        "notify/send"
        | "notify/send-for-action"
        | "notify/send-for-clicked"
        | "notify/send-for-dismissed" => text(&response["notificationId"]),
        "count/query" | "count/query-or" => {
            response["ok"] == true
                && response["count"].is_u64()
                && response.get("reason").is_none()
                && response.get("error").is_none()
        }
        _ => match case.message_type().split('.').next() {
            Some("serial" | "keys" | "media" | "ble" | "webrtc") => {
                devices::operation(name, request, response)
            }
            Some("fs" | "upload" | "resource") => files::operation(name, request, response),
            Some("cvm") => cvm::operation(name, request, response),
            _ => social::operation(name, request, response),
        },
    }
}

pub(super) fn push(push: &PushCase, event: &Value, replies: &BTreeMap<String, Value>) -> bool {
    let reply = |id: &str| replies.get(id).unwrap_or(&Value::Null);
    match push.id.as_str() {
        "identity/changed-sign-out" => {
            event["pubkey"] == "" && reply("identity/getPublicKey-signed-out")["pubkey"] == ""
        }
        "identity/changed-sign-in" => key(&event["pubkey"]),
        "theme/changed" => {
            colors(&event["theme"]) && event["theme"] == reply("theme/get-after-change")["theme"]
        }
        "relay/event" | "outbox/event" => {
            let item = &event["result"]["event"];
            let tag = if push.id == "relay/event" {
                "conformance-relay-push"
            } else {
                "conformance-outbox-push"
            };
            key(&item["id"])
                && item["kind"] == 1
                && item["tags"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|entry| entry[0] == "t" && entry[1] == tag))
        }
        "config/subscribe-snapshot" => {
            event.get("id").is_none() && event["values"] == settings("dark")
        }
        "config/values-commit" => {
            event["values"] == settings("light")
                && reply("config/get-after-commit")["values"] == event["values"]
        }
        "intent/changed-default" => {
            event["availability"]["hasDefault"] == true
                && reply("intent/available-after-default")["availability"] == event["availability"]
        }
        "dm/message" => {
            event["subscriptionId"] == reply("dm/subscribe")["subscriptionId"]
                && event["message"]["content"] == "hi"
                && text(&event["message"]["conversationId"])
        }
        "resource/cancel-drops-late-result" => {
            event["id"] == "resource/held-a" && event["blob"].is_string()
        }
        "fs/changed" => files::changed(event, reply("fs/watch"), reply("fs/read-after-change")),
        "cvm/event" => event.get("id").is_none() && text(&event["message"]["method"]),
        "cvm/server-request" => {
            event.get("id").is_none()
                && event["message"].get("id").is_some()
                && reply("cvm/respond-server-request").get("message").is_none()
        }
        _ => devices::push(&push.id, event, replies),
    }
}
