//! NAP-TORRENT #72 bc99787e3cf0. Ownership, terminal reads and fixture limits.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use kehto_mocks::{
    MockOptions, binary_length, create_mock_torrent_service, linux_distros, mock_metainfo,
    parse_torrent_source, torrent_status,
};
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use serde_json::{Value, json};

fn add(id: &str, options: Value) -> Value {
    let source = json!({"sourceType":"magnet","magnet":linux_distros()[0]["magnet"]});
    json!({"type":"torrent.add","id":format!("add-{id}"),"request":{"jobId":id,"source":source,"options":options}})
}

fn read(job: &str) -> Value {
    json!({"type":"torrent.read","id":"same","request":{"jobId":job,"fileIndex":0,"offset":0,"length":4,"waitMs":2000}})
}

#[test]
fn revocation_replaces_delayed_torrent_results_and_leaves_other_windows_untouched() {
    let mut mock = create_mock_torrent_service(
        MockOptions::default().with_override("torrent", json!({"latencyMs":20})),
    );
    mock.dispatch("a", &add("image", json!({})));
    mock.advance(2);
    mock.dispatch("a", &read("image"));
    let jobs = json!({"type":"torrent.jobs","id":"jobs"});
    mock.dispatch("a", &jobs);
    mock.dispatch("b", &jobs);
    let start = mock.mock.sent().len();
    mock.on_permission_revoked("a");
    let sent = mock.mock.sent();
    let revoked = &sent[start..];
    assert_eq!(revoked.len(), 3);
    assert_eq!(revoked[0].message["ack"]["error"], "permission-revoked");
    assert_eq!(
        revoked[1].message,
        json!({"type":"torrent.read.result","id":"same","result":{"ok":false,"error":"permission-revoked"}})
    );
    assert_eq!(revoked[2].message["error"], "permission-revoked");
    let remaining = mock.mock.advance_by(20);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].window_id, "b");
    assert_eq!(remaining[0].message["jobs"], json!([]));
}

#[test]
fn same_request_id_in_two_windows_has_two_independent_terminal_outcomes() {
    let mut mock = create_mock_torrent_service(MockOptions::default());
    for window in ["a", "b"] {
        assert_eq!(
            mock.dispatch(window, &add(window, json!({})))[0]["ack"]["ok"],
            true
        );
    }
    mock.advance(1);
    for window in ["a", "b", "a"] {
        assert!(mock.dispatch(window, &read(window)).is_empty());
    }
    mock.on_capability_revoked("unrelated", Some("torrent"));
    let state = mock.mock.state();
    assert_eq!(state["pendingReads"].as_object().unwrap().len(), 2);
    assert!(state.get("jobOrder").is_none());
    assert!(state["jobs"]["a"].get("owner").is_none());
    let cancel = json!({"type":"torrent.cancel","id":"stop","requestId":"same"});
    let responses = mock.dispatch("a", &cancel);
    assert_eq!(responses[0]["id"], "same");
    assert_eq!(responses[1]["id"], "stop");
    assert_eq!(responses[1]["result"]["cancelled"], true);
    mock.advance(2);
    assert_eq!(mock.dispatch("b", &cancel)[0]["result"]["cancelled"], false);
    let events = mock
        .mock
        .sent()
        .into_iter()
        .filter(|e| e.message["type"] == "torrent.read.result")
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].window_id, "a");
    assert_eq!(events[0].message["result"]["error"], "cancelled");
    assert_eq!(events[1].window_id, "b");
    assert_eq!(events[1].message["result"]["dataBase64"], "UysuRQ==");
}

#[test]
fn closing_a_document_retires_reads_and_recovery_checks_the_signed_principal() {
    let mut host = Runtime::default();
    let service = create_mock_torrent_service(
        MockOptions::default().with_override("torrent", json!({"progressPerStep":0.5})),
    );
    host.register_service("torrent", service.clone());
    let app = |window: &str, publisher: &str| {
        SessionEntry::new(window, "app", "a".repeat(64))
            .with_domains(["torrent"])
            .with_manifest_key(format!("nip5d:15129:{}", publisher.repeat(64)))
    };
    let original = host.register_session(app("tab", "b"));
    let request = add("keep", json!({"retention":"persistent"}));
    assert_eq!(
        host.handle_bound_message(&original, &request)[0].message["ack"]["ok"],
        true
    );
    service.advance(1);
    host.drain_deliveries();
    assert!(
        host.handle_bound_message(&original, &read("keep"))
            .is_empty()
    );
    let other = host.register_session(app("tab", "c"));
    service.advance(1);
    assert!(host.drain_deliveries().is_empty());
    let jobs = json!({"type":"torrent.jobs","id":"view"});
    assert_eq!(
        host.handle_bound_message(&other, &jobs)[0].message["jobs"],
        json!([])
    );
    let restored = host.register_session(app("new", "b"));
    let rows = host.handle_bound_message(&restored, &jobs);
    assert_eq!(rows[0].message["jobs"][0]["jobId"], "keep");
    assert_eq!(rows[0].message["jobs"][0]["progress"], 0.5);
    service.advance(1);
    let events = host.drain_deliveries();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].window_id, "new");
    assert_eq!(events[0].message["state"], "complete");
}

#[test]
fn limits_and_initial_file_selection_are_applied_before_accepting_a_job() {
    let service = create_mock_torrent_service(MockOptions::default());
    let options = json!({"fileSelection":{"indexes":[],"priority":3}});
    let accepted = service.dispatch("a", &add("first", options));
    assert_eq!(accepted[0]["ack"]["jobId"], "first");
    let bad = add("bad", json!({"fileSelection":{"indexes":[999]}}));
    assert_eq!(
        service.dispatch("a", &bad)[0]["ack"]["error"],
        "invalid-request"
    );
    service.advance(1);
    assert_eq!(
        service.dispatch("a", &read("first"))[0]["result"]["error"],
        "file-not-selected"
    );
    for i in 1..8 {
        assert_eq!(
            service.dispatch("a", &add(&i.to_string(), json!({})))[0]["ack"]["ok"],
            true
        );
    }
    let over = add("over", json!({}));
    assert_eq!(
        service.dispatch("a", &over)[0]["ack"]["error"],
        "quota-exceeded"
    );
    assert_eq!(service.dispatch("b", &over)[0]["ack"]["ok"], true);
    let remove = json!({"type":"torrent.remove","id":"remove","jobId":"first"});
    assert_eq!(service.dispatch("a", &remove)[0]["result"]["ok"], true);
    assert_eq!(
        service.dispatch("a", &add("first", json!({})))[0]["ack"]["error"],
        "job-conflict"
    );
}

#[test]
fn sources_reject_truncated_or_conflicting_identities_and_enforce_metainfo_bounds() {
    let catalog = linux_distros();
    let magnet =
        |s: &str| parse_torrent_source(&json!({"sourceType":"magnet","magnet":s}), catalog);
    assert_eq!(magnet("magnet:?xt=urn:btih:bad")["error"], "invalid-magnet");
    let two = format!(
        "magnet:?xt=urn:btih:{}&xt=urn:btih:{}",
        "a".repeat(40),
        "b".repeat(40)
    );
    assert_eq!(magnet(&two)["error"], "hash-mismatch");
    assert_eq!(
        magnet("magnet:?xt=urn:btmh:1220")["error"],
        "unsupported-format"
    );
    let meta = |bytes: &[u8]| {
        parse_torrent_source(
            &json!({"sourceType":"metainfo","metainfo":STANDARD.encode(bytes)}),
            catalog,
        )
    };
    let bytes = mock_metainfo(&catalog[0], &[]);
    assert_eq!(binary_length(&bytes), bytes.len());
    assert_eq!(meta(&bytes)["image"], catalog[0]);
    assert_eq!(meta(&bytes[..bytes.len() - 1])["error"], "invalid-source");
    for length in [1_048_577, 1_048_580] {
        assert_eq!(meta(&vec![0; length])["error"], "too-large");
    }
    let mock = create_mock_torrent_service(MockOptions::default());
    let options = json!({"trackers":["x".repeat(525_000)]});
    mock.dispatch("a", &add("large", options));
    mock.advance(1);
    let export = json!({"type":"torrent.exportMetainfo","id":"file","jobId":"large"});
    assert_eq!(
        mock.dispatch("a", &export)[0]["result"]["error"],
        "too-large"
    );
    assert!(
        torrent_status(&json!({"state":"queued"}), 0.25)
            .get("hashes")
            .is_none()
    );
}
