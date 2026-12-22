//! NAP-NZB #136 3a426fe433d4. Boundary conditions beyond the web scenarios.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use kehto_mocks::{
    MockOptions, create_mock_nzb_service, linux_distros, mock_nzb_document, mock_nzb_url,
};
use kehto_runtime::{Runtime, SessionEntry};
use serde_json::{Value, json};

fn add(source: Value) -> Value {
    json!({"type":"nzb.add","id":"a","request":{"downloaderId":"native","operationKey":"issue","source":source}})
}

fn url() -> Value {
    json!({"kind":"url","url":mock_nzb_url(&linux_distros()[0])})
}

#[test]
fn original_mutations_replay_after_delete_without_leaking_inputs() {
    let mock = create_mock_nzb_service(MockOptions::default());
    let mut request = add(url());
    request["request"]["password"] = json!("fixture-pass");
    let accepted = mock.dispatch("w", &request);
    assert_eq!(accepted[0]["result"]["job"]["jobId"], "job-1");
    assert!(!mock.mock.state().to_string().contains("fixture-pass"));
    mock.advance(7);
    let delete = json!({"type":"nzb.control","id":"b","request":{"jobId":"job-1","action":"delete","operationKey":"remove"}});
    let removed = mock.dispatch("w", &delete);
    assert_eq!(removed[0]["result"]["action"], "delete");
    assert_eq!(mock.dispatch("w", &delete), removed);
    assert_eq!(mock.dispatch("w", &request), accepted);
    request["request"]["password"] = json!("different-fixture");
    assert_eq!(mock.dispatch("w", &request)[0]["error"]["code"], "conflict");
    let mut fresh = delete;
    fresh["request"]["operationKey"] = json!("new");
    assert_eq!(mock.dispatch("w", &fresh)[0]["error"]["code"], "not_found");
    assert_eq!(
        mock.dispatch(
            "w",
            &json!({"type":"nzb.status","id":"status","jobId":"job-1"})
        )[0]["error"]["code"],
        "not_found"
    );
}

#[test]
fn replay_scope_cannot_be_forged_by_reusing_a_window_or_changing_a_field() {
    let mut host = Runtime::default();
    host.register_service("nzb", create_mock_nzb_service(MockOptions::default()));
    let app = |window: &str, publisher: &str| {
        SessionEntry::new(window, "app", "a".repeat(64))
            .with_domains(["nzb"])
            .with_manifest_key(format!("nip5d:15129:{}", publisher.repeat(64)))
    };
    let original = host.register_session(app("a", "b"));
    let request = add(url());
    let first = host.handle_bound_message(&original, &request);
    assert_eq!(first[0].message["result"]["job"]["jobId"], "job-1");
    let other = host.register_session(app("a", "c"));
    let status = json!({"type":"nzb.status","id":"s","jobId":"job-1","windowId":"a","owner":"b"});
    assert!(host.handle_bound_message(&original, &status).is_empty());
    assert_eq!(
        host.handle_bound_message(&other, &status)[0].message["error"]["code"],
        "invalid_request"
    );
    let status = json!({"type":"nzb.status","id":"s","jobId":"job-1"});
    assert_eq!(
        host.handle_bound_message(&other, &status)[0].message["error"]["code"],
        "not_found"
    );
    let restored = host.register_session(app("new", "b"));
    assert_eq!(
        host.handle_bound_message(&restored, &request)[0].message,
        first[0].message
    );
    assert_eq!(
        host.handle_bound_message(&restored, &status)[0].message["result"]["jobId"],
        "job-1"
    );
}

#[test]
fn pending_ids_are_unique_per_endpoint_until_delivery() {
    let mock = create_mock_nzb_service(
        MockOptions::default().with_override("nzb", json!({"latencyMs":20})),
    );
    let mut op = add(url());
    assert!(mock.dispatch("one", &op).is_empty());
    op["request"]["operationKey"] = json!("next");
    assert!(mock.dispatch("one", &op).is_empty());
    assert!(mock.dispatch("two", &op).is_empty());
    let first = mock.mock.advance_by(20);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].window_id, "one");
    assert_eq!(first[1].window_id, "two");
    assert_eq!(first[1].message["result"]["job"]["jobId"], "job-2");
    assert!(mock.dispatch("one", &op).is_empty());
    assert_eq!(
        mock.mock.advance_by(20)[0].message["result"]["job"]["jobId"],
        "job-3"
    );
}

#[test]
fn wire_identifiers_and_counts_follow_the_draft() {
    let mock = create_mock_nzb_service(MockOptions::default());
    let mut missing = add(url());
    missing["id"] = json!("");
    assert!(mock.dispatch("one", &missing).is_empty());
    assert_eq!(
        mock.dispatch("one", &add(url()))[0]["result"]["job"]["jobId"],
        "job-1"
    );
    mock.advance(7);
    for msg in [
        json!({"type":"nzb.status","id":"s"}),
        json!({"type":"nzb.jobs","id":"a","request":{"downloaderId":0}}),
        json!({"type":"nzb.jobs","id":"a","request":{"downloaderId":"native","limit":1u64<<53}}),
        json!({"type":"nzb.read","id":"r","request":{"jobId":"job-1","fileId":"","offset":0,"length":1}}),
        json!({"type":"nzb.read","id":"r","request":{"jobId":"job-1","fileId":"job-1.f1","offset":1u64<<53,"length":1}}),
        json!({"type":"nzb.read","id":"r","request":{"jobId":"job-1","fileId":"job-1.f1","offset":0,"length":1u64<<53}}),
    ] {
        assert_eq!(
            mock.dispatch("one", &msg)[0]["error"]["code"],
            "invalid_request"
        );
    }
}

#[test]
fn byte_sources_require_bounded_well_formed_nzb_segments() {
    let mock = create_mock_nzb_service(MockOptions::default());
    let image = &linux_distros()[0];
    let document = mock_nzb_document(image);
    let encoded = STANDARD.encode(document.as_bytes());
    assert!(include_str!("web/transfers.json").contains(&encoded));
    let check = |bytes: &[u8]| {
        mock.dispatch(
            "w",
            &add(json!({"kind":"bytes","dataBase64":STANDARD.encode(bytes)})),
        )[0]
        .clone()
    };
    let segment = image["nzbId"].as_str().unwrap();
    for invalid in [
        document.replace(segment, " "),
        document.replace("</file>", ""),
        document
            .replace("<file ", &format!("{}<file ", "<deep>".repeat(70)))
            .replace("</file>", &format!("</file>{}", "</deep>".repeat(70))),
        document.replace("<nzb ", "<!DOCTYPE nzb [<!ENTITY alt 'no'>]><nzb "),
        "<nzb/>".to_string(),
    ] {
        assert_eq!(
            check(invalid.as_bytes())["error"]["code"],
            "invalid_request"
        );
    }
    assert_eq!(check(&[255])["error"]["code"], "invalid_request");
    for length in [1_048_577, 1_048_580] {
        assert_eq!(check(&vec![0; length])["error"]["code"], "limit_exceeded");
    }
    let unknown = document.replace(segment, "other@server");
    assert_eq!(
        check(unknown.as_bytes())["error"]["code"],
        "backend_rejected"
    );
    mock.mock.reset();
    assert_eq!(
        check(document.as_bytes())["result"]["job"]["name"],
        image["fileName"]
    );
}
