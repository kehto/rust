//! NAP-WORKER PR 107 (597ce993) advanced past the recorded web release.
use kehto_mocks::*;
use kehto_runtime::ServiceHandler;
use serde_json::json;

#[test]
fn an_outstanding_request_id_belongs_to_the_first_request_on_that_endpoint() {
    let worker = create_mock_worker_service(MockOptions {
        latency_ms: 10,
        ..Default::default()
    });
    let create = json!({"type":"worker.create","id":"same","source":"echo"});
    let info = json!({"type":"worker.info","id":"same"});
    for (owner, request) in [
        ("one", &create),
        ("one", &info),
        ("one", &create),
        ("two", &create),
    ] {
        assert!(worker.dispatch(owner, request).is_empty());
    }
    let delivered = worker.mock.advance_by(10);
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[0].window_id, "one");
    assert_eq!(delivered[1].window_id, "two");
    assert_ne!(
        delivered[0].message["workerId"],
        delivered[1].message["workerId"]
    );
    assert_eq!(worker.mock.state()["workers"].as_object().unwrap().len(), 2);
    worker.dispatch("one", &info);
    assert_eq!(
        worker.mock.advance_by(10)[0].message["type"],
        "worker.info.result"
    );
}

#[test]
fn an_oversized_output_closes_once_and_prevents_pending_frames_from_arriving() {
    let worker = create_mock_worker_service(
        MockOptions::default().with_override("worker", json!({"limits":{"maxMessageBytes":16}})),
    );
    let start = json!({"type":"worker.create","id":"new","source":"echo"});
    let result = worker.dispatch("one", &start);
    let id = result[0]["workerId"].as_str().unwrap();
    worker.dispatch("one", &json!({"type":"worker.send","workerId":id,"data":1}));
    assert!(!worker.emit_message(id, &json!("猫猫猫猫猫")));
    let sent = worker.mock.sent();
    assert_eq!(sent[1].message["type"], "worker.error");
    assert_eq!(sent[1].message["error"]["code"], "LIMIT_EXCEEDED");
    assert_eq!(
        sent[2].message,
        json!({"type":"worker.closed","workerId":id,"reason":"limitExceeded"})
    );
    assert!(!worker.crash(id, "late"));
    assert!(worker.mock.advance_by(10).is_empty());
    let terminate = json!({"type":"worker.terminate","id":"stop","workerId":id});
    assert_eq!(
        worker.dispatch("one", &terminate),
        [json!({"type":"worker.terminate.result","id":"stop","ok":true})]
    );
}

#[test]
fn policy_revocation_preserves_the_closed_handle_until_the_endpoint_retires() {
    let mut entry = (**WORKER_MOCK_ENTRY).clone();
    entry.routes.push("worker.future".into());
    let mut worker = entry.create(MockOptions::default()).unwrap();
    let result = worker.dispatch(
        "one",
        &json!({"type":"worker.create","id":"new","source":"echo"}),
    );
    let id = &result[0]["workerId"];
    assert!(
        worker
            .dispatch(
                "one",
                &json!({"type":"worker.future","workerId":id,"id":"unknown","data":"ignored"})
            )
            .is_empty()
    );
    assert!(worker.mock.advance_by(20).is_empty());
    worker.on_permission_revoked("one");
    worker.on_permission_revoked("one");
    let sent = worker.mock.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].message["reason"], "revoked");
    let post = json!({"type":"worker.post","id":"p","workerId":id,"data":1});
    assert_eq!(
        worker.dispatch("one", &post)[0]["error"]["code"],
        "WORKER_CLOSED"
    );
    worker.on_window_destroyed("one");
    assert_eq!(
        worker.dispatch("one", &post)[0]["error"]["code"],
        "NOT_FOUND"
    );
}
