use std::collections::BTreeSet;

use super::{key, text};
use serde_json::Value;

fn entry(item: &Value) -> bool {
    let (Some(tools), Some(hashes)) = (item["tools"].as_array(), item["schemaHashes"].as_array())
    else {
        return false;
    };
    let expected: BTreeSet<_> = tools
        .iter()
        .map(|tool| tool["schemaHash"].as_str())
        .collect();
    !tools.is_empty()
        && tools.iter().all(|tool| {
            text(&tool["name"]) && tool["inputSchema"].is_object() && key(&tool["schemaHash"])
        })
        && expected.len() == hashes.len()
        && expected == hashes.iter().map(Value::as_str).collect()
}

pub(super) fn operation(name: &str, q: &Value, r: &Value) -> bool {
    let failure = |label: &str| {
        r["error"] == label
            && ["message", "entry", "servers", "result"]
                .iter()
                .all(|field| r.get(field).is_none())
    };
    match name {
        "cvm/request" | "cvm/request-session" | "cvm/request-server-session" => {
            r["message"]["jsonrpc"] == "2.0"
                && r["message"]["id"] == q["message"]["id"]
                && r["message"]["result"].is_object()
        }
        "cvm/request-notification"
        | "cvm/request-cancel-settled"
        | "cvm/respond-server-request"
        | "cvm/close"
        | "cvm/close-session"
        | "cvm/close-server-session" => r.as_object().is_some_and(|obj| obj.len() == 2),
        "cvm/request-duplicate-id"
        | "cvm/request-unmatched-response"
        | "cvm/request-missing-message"
        | "cvm/request-null-id"
        | "cvm/request-result-and-error" => failure("invalid message"),
        "cvm/discover-invalid-limit"
        | "cvm/close-malformed-server"
        | "cvm/request-malformed-server" => failure("invalid request"),
        "cvm/request-timeout-zero" => failure("invalid timeout"),
        "cvm/registry.describe-unknown-family" => failure("family not found"),
        "cvm/registry.call-wrong-tool" => failure("schema mismatch"),
        "cvm/registry.list" => r["entries"]
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(entry)),
        "cvm/registry.describe" => entry(&r["entry"]),
        "cvm/registry.has" => r["has"] == true,
        "cvm/registry.call" => r["result"]["content"][0]["text"] == "conformance",
        _ => false,
    }
}
