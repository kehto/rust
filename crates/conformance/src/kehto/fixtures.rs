//! Bind the reference corpus to local fixture addresses and runtime-issued ids.
//! The transcript records these resolved inputs, including negative test cases.

use std::{collections::BTreeMap, sync::LazyLock};

use kehto_mocks::{MOCK_CVM_SERVERS, MockOptions, resolve_mock_user, standard_gamepad};
use serde_json::{Value, json};

use crate::OperationCase;

pub(super) static SEED_EVENT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../fixtures/outbox-event.json"))
        .expect("signed web outbox fixture")
});

pub(super) fn resource_url(id: &str) -> &'static str {
    crate::CASES
        .iter()
        .find(|row| row.id == id)
        .and_then(|row| row.envelope["url"].as_str())
        .expect("resource fixture URL")
}

pub(super) fn options() -> MockOptions {
    let sensor = json!({"device":{"name":"Conformance sensor","services":[
        {"uuid":"180f","characteristics":[{
            "uuid":"2a19","properties":{"read":true,"write":true},"value":[87]
        }]},
        {"uuid":"180d","characteristics":[{
            "uuid":"2a37","properties":{"notify":true},"value":[0,60]
        }]}
    ]}});
    let resources = json!({
        "latencyMs":1,
        "resources":{
            (resource_url("resource/bytes")):{"bytes":[0,1,2,255]},
            (resource_url("resource/bytes-empty")):{"bytes":[]},
            (resource_url("resource/bytes-text")):{"bytes":[104,101,108,108,111],"mime":"text/plain"},
            (resource_url("resource/held-a")):{"bytes":[1,2,3]}
        }
    });
    let mut pad = standard_gamepad(0, "primary");
    pad["timestamp"] = json!(kehto_mocks::MOCK_EPOCH_SECONDS * 1000);
    let pads = json!({"pads":[pad,standard_gamepad(1,"secondary")]});
    MockOptions::default()
        .with_override("ble", sensor)
        .with_override("resource", resources)
        .with_override("gamepad", pads)
}

pub(super) fn sample_path(value: &Value) -> Value {
    json!(
        value
            .as_str()
            .unwrap_or_default()
            .replacen("/conformance/", "/downloads/", 1)
    )
}

pub(super) fn echo_key() -> &'static str {
    MOCK_CVM_SERVERS[0]["server"]["pubkey"]
        .as_str()
        .expect("bundled EchoVM")
}

fn cvm(item: &OperationCase, input: &mut Value, replies: &BTreeMap<String, Value>) {
    if input["server"]["pubkey"] == "c".repeat(64) {
        input["server"]["pubkey"] = json!(echo_key());
    }
    for field in ["selector", "query"] {
        if input[field]["family"] == "conformance-echo" {
            input[field]["family"] = json!("echo");
        }
    }
    if item.id == "cvm/respond-server-request"
        && let Some(message) = replies.get("cvm/server-request")
    {
        input["message"]["id"] = message["message"]["id"].clone();
    }
}

pub(super) fn request(item: &OperationCase, replies: &BTreeMap<String, Value>) -> Value {
    let mut input = item.request(replies);
    let response = |id: &str| replies.get(id).unwrap_or(&Value::Null);
    match item.id.as_str() {
        "common/react" => input["targetEventId"] = SEED_EVENT["id"].clone(),
        "dm/messages" | "dm/subscribe" => input["conversationId"] = json!("conv-bob"),
        "dm/send" => input["recipients"] = json!([resolve_mock_user(Some("bob"))]),
        "dm/unsubscribe" => {
            input["subscriptionId"] = response("dm/subscribe")["subscriptionId"].clone()
        }
        "serial/close-after-event" => {
            input["sessionId"] = response("serial/open-for-event")["session"]["id"].clone()
        }
        "upload/upload" => {
            // The browser adapter maps structured-clone Blob to bytes and MIME on the native boundary.
            let data = input["request"]["data"]["$blob"].clone();
            input["request"]["data"] = data["bytes"].clone();
            input["request"]["mimeType"] = data["type"].clone();
        }
        name if name.starts_with("fs/") => {
            for field in ["path", "fromPath", "toPath"] {
                if input[field].is_string() {
                    input[field] = sample_path(&input[field]);
                }
            }
        }
        name if name.starts_with("cvm/") => cvm(item, &mut input, replies),
        name if name.starts_with("webrtc/") => {
            if let Some(case) = match input["sessionId"].as_str() {
                Some("sess-1") => Some("webrtc/open-direct"),
                Some("sess-2") => Some("webrtc/open-lossy-room"),
                _ => None,
            } {
                input["sessionId"] = response(case)["session"]["id"].clone();
            }
        }
        _ => {}
    }
    input
}
