//! Exercise simulated upload progress and ownership under virtual time.

use kehto_mocks::{MOCK_EPOCH_SECONDS, MockOptions, MockService, create_mock_upload_service};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn start(upload: &MockService, owner: &str) -> Value {
    upload.dispatch(
        owner,
        &json!({"type":"upload.upload","id":"7","request":{"data":[1,2,3,4,5]}}),
    )[0]["result"]
        .clone()
}

fn staged() -> MockService {
    create_mock_upload_service(MockOptions::default().with_override(
        "upload",
        json!({
            "staged":true, "autoAdvanceMs":10, "progressSteps":3
        }),
    ))
}

#[test]
fn progress_uses_deadlines_and_notifies_only_owners_once() {
    let service = staged();
    let first = start(&service, "one");
    let second = start(&service, "two");
    assert_eq!(
        first,
        json!({"status":"uploading","ok":true,"uploadId":"upload-1","rail":"blossom"})
    );
    assert_eq!(second["uploadId"], "upload-2");
    assert!(service.mock.advance_by(9).is_empty());
    let deliveries = service.mock.advance_by(1);
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[0].window_id, "one");
    assert_eq!(deliveries[1].window_id, "two");
    assert_eq!(
        deliveries[0].message,
        json!({
            "type":"upload.status.changed","status":{"ok":true,"uploadId":"upload-1",
            "rail":"blossom","status":"uploading","bytesSent":2,"bytesTotal":5,
            "updatedAt":MOCK_EPOCH_SECONDS * 1000 + 10}
        })
    );
    assert!(service.fail_upload("upload-2", Some("upload interrupted")));
    let last = service.mock.sent().pop().unwrap();
    assert_eq!(last.window_id, "two");
    assert_eq!(last.message["status"]["error"], "upload interrupted");
    assert_eq!(last.message["status"]["ok"], false);
    assert_eq!(last.message["status"]["status"], "failed");
    assert!(!service.advance_upload(Some("upload-2")));
    assert!(!service.fail_upload("upload-2", None));
    let rest = service.mock.advance_by(100);
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].message["status"]["bytesSent"], 4);
    assert_eq!(
        rest[1].message["status"]["updatedAt"],
        MOCK_EPOCH_SECONDS * 1000 + 30
    );
    assert_eq!(rest[1].message["status"]["status"], "complete");
    assert_eq!(rest[1].message["status"]["bytesSent"], 5);
    assert!(!service.advance_upload(None));
    assert!(!service.fail_upload("absent", None));
    assert_eq!(service.mock.state()["timers"], json!({}));
}

#[test]
fn manual_progress_and_window_lifecycle_clear_timers() {
    let mut service = staged();
    start(&service, "one");
    start(&service, "two");
    assert!(service.advance_upload(None));
    assert!(service.advance_upload(Some("upload-1")));
    service.on_window_destroyed("one");
    assert!(!service.advance_upload(Some("upload-1")));
    assert_eq!(service.mock.advance_by(10).len(), 1);
    assert!(service.fail_upload("upload-2", None));
    assert!(service.mock.advance_by(100).is_empty());
    start(&service, "three");
    service.mock.reset();
    assert!(service.mock.advance_by(100).is_empty());
    assert_eq!(service.mock.state()["uploads"], json!({}));
}

#[test]
fn invalid_requests_create_no_records() {
    let upload = create_mock_upload_service(Default::default());
    for req in [json!({}), json!({"data":[256]}), json!({"data":"AQ=="})] {
        let reply = upload.dispatch("a", &json!({"type":"upload.upload","id":"7","request":req}));
        assert_eq!(reply[0]["error"], "invalid request");
    }
    let status = upload.dispatch("a", &json!({"type":"upload.status","id":"8","uploadId":""}));
    assert_eq!(status[0]["error"], "invalid uploadId");
    let first = start(&upload, "a");
    assert_eq!(first["uploadId"], "upload-1");
    assert_eq!(first["status"], "complete");
    assert!(upload.mock.advance_by(100).is_empty());
}
