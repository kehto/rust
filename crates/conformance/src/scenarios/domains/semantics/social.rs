use super::{key, text};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const HEX: &str = "3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d";
const NPUB: &str = "npub180cvv07tjdrrgpa0j7j7tmnyl2yr6yr7l8j4s3evf6u64th6gkwsyjh6w6";

fn published(request: &Value, result: &Value, encrypted: bool) -> bool {
    let event = &result["event"];
    let template = &request["event"];
    result["ok"] == true
        && result["eventId"] == event["id"]
        && key(&event["id"])
        && key(&event["pubkey"])
        && event["sig"]
            .as_str()
            .is_some_and(|sig| sig.len() == 128 && sig.bytes().all(|b| b.is_ascii_hexdigit()))
        && event["kind"] == template["kind"]
        && text(&event["content"])
        && (event["content"] != template["content"]) == encrypted
}

fn queried(result: &Value, domain: &str) -> bool {
    let Some(events) = result["events"].as_array() else {
        return false;
    };
    let mut ids = BTreeSet::new();
    events
        .iter()
        .all(|item| key(&item["event"]["id"]) && ids.insert(item["event"]["id"].as_str()))
        && events
            .iter()
            .any(|item| item["event"]["content"] == format!("conformance {domain} publish"))
}

fn availability(data: &Value) -> bool {
    let Some(candidates) = data["candidates"].as_array() else {
        return false;
    };
    text(&data["archetype"])
        && data["hasDefault"].is_boolean()
        && data["available"] == !candidates.is_empty()
        && candidates.iter().all(|handler| {
            text(&handler["id"])
                && handler["contracts"].as_array().is_some_and(|contracts| {
                    !contracts.is_empty()
                        && contracts.iter().all(|contract| {
                            let role = data["archetype"].as_str().unwrap_or_default();
                            let prefix = format!("napplet:{role}/");
                            contract["convention"].as_str().is_some_and(|value| {
                                value.strip_prefix(&prefix).is_some_and(|action| {
                                    handler["actions"]
                                        .as_array()
                                        .is_some_and(|list| list.contains(&json!(action)))
                                        && handler["conventions"]
                                            .as_array()
                                            .is_some_and(|list| list.contains(&json!(value)))
                                })
                            })
                        })
                })
        })
}

fn conversation(thread: &Value) -> bool {
    text(&thread["id"])
        && matches!(thread["kind"].as_str(), Some("direct" | "group"))
        && thread["unread"].is_u64()
        && thread["participants"]
            .as_array()
            .is_some_and(|list| list.iter().all(|p| key(&p["pubkey"])))
}

pub(super) fn operation(name: &str, q: &Value, r: &Value) -> bool {
    match name {
        "relay/publish" | "outbox/publish" => published(q, r, false),
        "relay/publishEncrypted" => published(q, r, true),
        "relay/query" => queried(r, "relay"),
        "outbox/query" => queried(r, "outbox"),
        "outbox/getEvent" => {
            r["event"]["id"] == q["eventId"] || r["result"]["event"]["id"] == q["eventId"]
        }
        "outbox/resolveRelays" => {
            r["plan"]["relays"].is_array()
                && matches!(
                    r["plan"]["source"].as_str(),
                    Some("nip65" | "cache" | "policy" | "fallback")
                )
        }
        "common/encodeNip19" => r["ok"] == true && r["value"] == NPUB && r["nip19Type"] == "npub",
        "common/decodeNip19" => r["ok"] == true && r["hex"] == HEX && r["nip19Type"] == "npub",
        "common/decodeNip19-nprofile" => {
            r["ok"] == true
                && r["pubkey"] == HEX
                && r["nip19Type"] == "nprofile"
                && r["relays"] == json!(["wss://r.x.com", "wss://djbas.sadkb.com"])
        }
        "intent/available" => {
            r["availability"]["archetype"] == "note"
                && r["availability"]["available"] == true
                && availability(&r["availability"])
        }
        "intent/available-none" => {
            r["availability"]["available"] == false && r["availability"]["candidates"] == json!([])
        }
        "intent/handlers" => r["handlers"]
            .as_array()
            .is_some_and(|handlers| !handlers.is_empty() && handlers.iter().all(availability)),
        "intent/invoke" => {
            let item = &r["result"];
            item["ok"] == true
                && item["archetype"] == "note"
                && item["action"] == "open"
                && item["convention"] == "napplet:note/open"
                && text(&item["handler"])
        }
        "intent/invoke-inconsistent" | "intent/invoke-no-handler" | "intent/invoke-unsupported" => {
            r["result"]["ok"] == false && text(&r["result"]["error"])
        }
        "link/open" => {
            r["status"] == "denied" || (r["status"] == "opened" && r.get("error").is_none())
        }
        "link/open-file" | "link/open-javascript" | "link/open-data" | "link/open-relative" => {
            r["status"] == "denied"
        }
        "dm/status" => {
            r["available"].is_boolean()
                && r["implementations"].is_array()
                && r["capabilities"].is_array()
                && r.get("ownerPubkey").is_none_or(key)
        }
        "dm/conversations" => r["conversations"]
            .as_array()
            .is_some_and(|threads| threads.iter().all(conversation)),
        "dm/messages" => r["messages"].as_array().is_some_and(|list| {
            list.iter().all(|message| {
                text(&message["id"])
                    && message["conversationId"] == q["conversationId"]
                    && message["content"].is_string()
            })
        }),
        "dm/send" => {
            r["ok"] == true && r["message"]["content"] == q["content"] && text(&r["message"]["id"])
        }
        "dm/send-invalid-recipient" | "dm/unsubscribe-unknown" => {
            text(&r["error"]) && r.get("ok").is_none() && r.get("message").is_none()
        }
        _ => false,
    }
}
