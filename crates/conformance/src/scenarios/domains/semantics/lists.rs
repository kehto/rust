//! NAP-LISTS PR 68, 7cf00cd. The three web fixtures cover both forms of
//! ListRef. The Rust probe also compares returned event tags across operations.

use serde_json::{Value, json};

use super::{key, text};

fn support(row: &Value) -> bool {
    row["kind"].is_u64()
        && text(&row["type"])
        && row["addressable"].is_boolean()
        && row.get("privateItems").is_none_or(Value::is_boolean)
        && row.get("supportedItemTypes").is_none_or(|items| {
            items
                .as_array()
                .is_some_and(|values| values.iter().all(text))
        })
}

pub(super) fn supported(reply: &Value) -> bool {
    reply["lists"].as_array().is_some_and(|lists| {
        lists.iter().all(support)
            && lists.iter().any(|entry| {
                entry["kind"] == 10000
                    && entry["type"] == "mute-list"
                    && entry["addressable"] == false
                    && entry.get("supportedItemTypes").is_none_or(|items| {
                        items
                            .as_array()
                            .is_some_and(|values| values.contains(&json!("pubkey")))
                    })
            })
    })
}

pub(super) fn mutation(request: &Value, reply: &Value, previous: Option<&Value>) -> bool {
    let adding = request["type"] == "lists.add";
    let count = if adding { "added" } else { "removed" };
    if reply["ok"] != true
        || reply.get(count).is_some_and(|n| n != 1)
        || reply.get("eventId").is_some_and(|id| !key(id))
    {
        return false;
    }
    // Both the counters and the event are optional on the wire. When a
    // target returns an event, check the actual NIP-51 mutation as well.
    let Some(event) = reply.get("event") else {
        return true;
    };
    let Some(tags) = event["tags"].as_array() else {
        return false;
    };
    if event["kind"] != 10000
        || !key(&event["id"])
        || reply.get("eventId").is_some_and(|id| id != &event["id"])
    {
        return false;
    }
    let item = json!(["p", request["items"][0]["value"]]);
    let matching = tags.iter().filter(|tag| **tag == item).count();
    if adding {
        return matching == 1 && tags.last() == Some(&item);
    }
    matching == 0
        && previous
            .and_then(|prior| prior.get("event"))
            .is_none_or(|prior| {
                event["pubkey"] == prior["pubkey"]
                    && event["content"] == prior["content"]
                    && prior["tags"].as_array().is_some_and(|existing| {
                        existing.contains(&item)
                            && existing.iter().filter(|tag| **tag != item).eq(tags)
                    })
            })
}
