//! Check service controls and deferred messages against real runtime registrations.

use kehto_mocks::{
    MockOptions, create_mock_blossom_service, create_mock_fs_service, create_mock_resource_service,
    create_mock_upload_service,
};
use kehto_runtime::{Runtime, SessionEntry};
use serde_json::json;

fn session(window: &str) -> SessionEntry {
    SessionEntry::new(window, "viewer", "artifact")
        .with_domains(["fs", "resource", "blossom", "upload"])
}

#[test]
fn replacing_a_window_retires_its_watches_and_upload_controls() {
    let mut runtime = Runtime::default();
    let fs = create_mock_fs_service(Default::default());
    let upload = create_mock_upload_service(
        MockOptions::default().with_override("upload", json!({"staged":true})),
    );
    runtime.register_service("fs", fs.clone());
    runtime.register_service("upload", upload.clone());
    let owner = runtime.register_session(session("owner"));
    let other = runtime.register_session(session("other"));
    let watch = json!({"type":"fs.watch","id":"w","path":"/downloads"});
    let created = runtime.handle_bound_message(&owner, &watch);
    assert_eq!(created[0].message["watchId"], "fs-watch-1");
    assert!(fs.write_file("/downloads/a", b"fixture"));
    let deliveries = runtime.drain_deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].window_id, "owner");
    assert_eq!(deliveries[0].message["type"], "fs.changed");
    let start = json!({"type":"upload.upload","id":"u","request":{"data":[1]}});
    let started = runtime.handle_bound_message(&owner, &start);
    let id = started[0].message["result"]["uploadId"].as_str().unwrap();
    let query = json!({"type":"upload.status","id":"q","uploadId":id});
    assert_eq!(
        runtime.handle_bound_message(&other, &query)[0].message["error"],
        "unknown upload"
    );
    assert!(upload.advance_upload(Some(id)));
    let progress = runtime.drain_deliveries();
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].window_id, "owner");
    assert_eq!(progress[0].message["type"], "upload.status.changed");

    let new_owner = runtime.register_session(session("owner"));
    assert!(runtime.handle_bound_message(&owner, &watch).is_empty());
    assert_eq!(
        runtime.handle_bound_message(&new_owner, &query)[0].message["error"],
        "unknown upload"
    );
    assert!(!upload.advance_upload(Some(id)));
    assert!(fs.write_file("/downloads/b", b"later"));
    assert!(runtime.drain_deliveries().is_empty());
}

#[test]
fn resource_terminals_use_the_original_request_endpoint() {
    let mut runtime = Runtime::default();
    let resource = create_mock_resource_service(MockOptions {
        latency_ms: 5,
        ..Default::default()
    });
    runtime.register_service("resource", resource.clone());
    let owner = runtime.register_session(session("owner"));
    let other = runtime.register_session(session("second"));
    let request = json!({"type":"resource.bytes","id":"shared","url":"data:,live"});
    for token in [&owner, &other] {
        assert!(runtime.handle_bound_message(token, &request).is_empty());
    }
    let fresh = runtime.register_session(session("owner"));
    resource.mock.advance_by(5);
    let messages = runtime.drain_deliveries();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].window_id, "second");
    assert_eq!(
        messages[0].message,
        json!({"type":"resource.bytes.result","id":"shared","mime":"text/plain","blob":"bGl2ZQ=="})
    );
    assert!(runtime.handle_bound_message(&fresh, &request).is_empty());
    runtime.unregister_service("resource");
    assert!(resource.mock.advance_by(5).is_empty());
    assert!(runtime.drain_deliveries().is_empty());
}

#[test]
fn blossom_extension_requires_an_exposed_domain_and_exact_route() {
    let mut runtime = Runtime::default();
    let blossom = create_mock_blossom_service(Default::default());
    runtime.register_service("blossom", blossom.clone());
    let owner = runtime.register_session(session("owner"));
    let denied = runtime
        .register_session(SessionEntry::new("other", "viewer", "artifact").with_domains(["fs"]));
    let query = json!({"type":"blossom.servers","id":"s"});
    assert!(runtime.handle_bound_message(&denied, &query).is_empty());
    assert!(
        runtime
            .handle_bound_message(&owner, &json!({"type":"blossom.fetch","id":"f"}))
            .is_empty()
    );
    let replies = runtime.handle_bound_message(&owner, &query);
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0].message["result"]["result"]["event"]["kind"],
        10063
    );
    assert_eq!(blossom.mock.sent().len(), 1);
}
