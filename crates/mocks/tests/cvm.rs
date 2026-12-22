//! Replay NAP-CVM behaviors from Kehto web and compare every envelope.

use kehto_mocks::{
    MOCK_CVM_ANNOUNCEMENT_KINDS, MOCK_CVM_SERVERS, MockOptions, MockService, find_mock_domain,
    try_create_mock_cvm_service,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn string(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn run(service: &mut MockService, step: &Value) -> Value {
    let args = &step["args"];
    match string(&step["action"]) {
        "advance" => {
            service.mock.advance_by(args[0].as_u64().unwrap());
        }
        "message" => {
            service.dispatch(string(&args[0]), &args[1]);
        }
        "emitNotification" => {
            return json!(service.emit_notification(
                string(&args[0]),
                string(&args[1]),
                string(&args[2]),
                args.get(3).cloned(),
            ));
        }
        "emitServerRequest" => {
            return json!(service.emit_server_request(
                string(&args[0]),
                string(&args[1]),
                string(&args[2]),
                args.get(3).cloned(),
            ));
        }
        "onWindowDestroyed" => service.on_window_destroyed(string(&args[0])),
        "onCapabilityRevoked" => service.on_capability_revoked(string(&args[0]), args[1].as_str()),
        action => panic!("unrecognized action {action}"),
    }
    Value::Null
}

#[test]
fn web_cvm_transcript_covers_all_request_types_and_endpoint_controls() {
    let expected: Value = serde_json::from_str(include_str!("web/cvm.json")).unwrap();
    let options = MockOptions::default().with_override("cvm", expected["options"].clone());
    let mut service = try_create_mock_cvm_service(options).unwrap();
    assert_eq!(service.descriptor().version, "1.0.0");
    assert_eq!(
        service.mock.routes(),
        [
            "cvm.discover",
            "cvm.request",
            "cvm.close",
            "cvm.registry.list",
            "cvm.registry.has",
            "cvm.registry.describe",
            "cvm.registry.call",
        ]
    );
    let spec = &find_mock_domain("cvm").unwrap().spec;
    assert_eq!(spec.pr, Some(31));
    assert!(spec.sha.starts_with("28cf1bdb5c64"));
    assert_eq!(MOCK_CVM_ANNOUNCEMENT_KINDS, [11316, 11317, 11318]);
    assert_eq!(service.mock.state()["servers"], json!(*MOCK_CVM_SERVERS));

    let mut offset = 0;
    for (index, step) in expected["steps"].as_array().unwrap().iter().enumerate() {
        let value = run(&mut service, step);
        assert_eq!(value, step["value"], "step {index} control return");
        let sent = service.mock.sent();
        assert_eq!(
            json!(&sent[offset..]),
            step["sent"],
            "step {index} with {}",
            step["args"]
        );
        offset = sent.len();
    }
    let final_state = service.mock.state();
    assert_eq!(final_state["sessions"], expected["sessions"]);
    assert_eq!(final_state["serverRequests"], expected["serverRequests"]);
    assert!(final_state.get("_cvm").is_none());
    service.mock.reset();
    assert!(service.mock.sent().is_empty());
    assert_eq!(service.mock.state()["sessions"], json!({}));
    assert_eq!(service.mock.state()["serverRequests"], 0);
}
