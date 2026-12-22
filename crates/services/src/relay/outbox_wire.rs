//! Convert untrusted wire options into typed host requests.

use super::outbox_types::*;
use serde_json::{Value, json};

pub(super) const INVALID: &str = "invalid filter";
pub(super) const HINTS_REQUIRE_PLANNING: &str =
    "relay hints require RuntimeAdapter.permissions and planned OUTBOX execution";

fn list(values: &Value) -> Vec<String> {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub(super) fn guard_hints(message: &Value, scoped: bool) -> Result<(), &'static str> {
    if !scoped
        && message["options"]["relays"]
            .as_array()
            .is_some_and(|urls| !urls.is_empty())
    {
        Err(HINTS_REQUIRE_PLANNING)
    } else {
        Ok(())
    }
}

pub(super) fn target(raw: &Value) -> Result<OutboxTarget, &'static str> {
    if !raw.is_object() {
        return Err(INVALID);
    }
    Ok(OutboxTarget {
        authors: list(&raw["authors"]),
        pubkey: raw["pubkey"].as_str().map(str::to_owned),
        direction: if raw["direction"] == "write" {
            OutboxDirection::Write
        } else {
            OutboxDirection::Read
        },
    })
}

pub(super) fn publish_options(raw: &Value) -> OutboxPublishOptions {
    OutboxPublishOptions {
        relays: list(&raw["relays"]),
        to_outbox: raw["toOutbox"].as_bool().unwrap_or(true),
        to_inboxes: list(&raw["toInboxes"]),
    }
}

pub(super) struct ReadRequest {
    pub filters: Vec<Value>,
    pub options: OutboxQueryOptions,
    pub event_id: Option<String>,
}

impl ReadRequest {
    pub fn parse(msg: &Value) -> Result<Self, &'static str> {
        let options = &msg["options"];
        let relays = list(&options["relays"]);
        let timeout_ms = options["timeoutMs"].as_u64();
        if msg["type"] == "outbox.getEvent" {
            let id = msg["eventId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(INVALID)?;
            let (filter, options) = OutboxEventOptions {
                author: options["author"].as_str().map(str::to_owned),
                relays,
                timeout_ms,
            }
            .query(id);
            return Ok(Self {
                filters: vec![filter],
                options,
                event_id: Some(id.into()),
            });
        }
        let raw = &msg["filters"];
        let candidates = raw
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(raw));
        let filters: Vec<_> = candidates
            .iter()
            .filter(|v| v.is_object())
            .cloned()
            .collect();
        if filters.is_empty() {
            return Err(INVALID);
        }
        let options = OutboxQueryOptions {
            authors: list(&options["authors"]),
            relays,
            limit: options["limit"].as_u64().and_then(|n| n.try_into().ok()),
            timeout_ms,
        };
        Ok(Self {
            filters,
            options,
            event_id: None,
        })
    }
}

pub(super) fn reply(kind: &str, id: &str, mut fields: Value) -> Value {
    fields["type"] = Value::String(format!("{kind}.result"));
    fields["id"] = Value::String(id.into());
    fields
}

pub(super) fn read_result(id: &str, event_id: Option<&str>, result: OutboxResult) -> Value {
    match event_id {
        Some(event_id) => reply("outbox.getEvent", id, json!(result.event(event_id))),
        None => reply("outbox.query", id, json!(result)),
    }
}

pub(super) fn closed(sub_id: &str, reason: Option<&str>) -> Value {
    let mut msg = json!({"type":"outbox.closed","subId":sub_id});
    if let Some(reason) = reason {
        msg["reason"] = Value::String(reason.into());
    }
    msg
}

pub(super) fn rejected(kind: &str, id: &str, error: &str) -> Value {
    let fields = match kind {
        "outbox.subscribe" => return closed(id, Some(error)),
        "outbox.query" => json!({"events":[],"error":error}),
        "outbox.publish" => json!({"ok":false,"error":error}),
        _ => json!({"error":error}),
    };
    reply(kind, id, fields)
}
