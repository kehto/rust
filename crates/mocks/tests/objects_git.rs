//! NAP-GIT draft 137 at a73bf8de. Exercise endpoint and storage boundaries
//! beyond the web examples, including byte paths that need not be UTF-8.

use kehto_mocks::{MockOptions, MockService, create_mock_git_service, encode_base64};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn call(s: &MockService, op: &str, mut fields: Value) -> Value {
    fields["type"] = format!("git.{op}").into();
    fields["id"] = "test".into();
    s.dispatch("client", &fields).remove(0)
}

fn open(s: &MockService) -> Value {
    call(s, "open", json!({}))["result"]["repository"].clone()
}

fn put(path: &[u8]) -> Value {
    json!({"action":"put","path":encode_base64(path),"data":"SGkK","mode":"100644"})
}

fn commit(s: &MockService, repo: &Value, changes: Vec<Value>) -> Value {
    call(
        s,
        "createCommit",
        json!({"repository":repo,"request":{"parent":null,"message":"Initial\n","changes":changes}}),
    )
}

#[test]
fn raw_names_remain_distinct_and_messages_are_byte_exact() {
    let service = create_mock_git_service(MockOptions::default());
    let repository = open(&service);
    let response = commit(&service, &repository, vec![put(b"README.md")]);
    assert_eq!(
        response["result"]["oid"],
        "eb7f6a0e5a12e427bec3f9af5fd505fc2efc1fa4"
    );
    let changes = vec![put(&[0xfe]), put(&[0xff]), put(b"file/b"), put(b"file.md")];
    let response = commit(&service, &repository, changes);
    let oid = &response["result"]["oid"];
    let result = call(&service, "get", json!({"repository":repository,"oid":oid}));
    let tree = &result["result"]["commit"]["tree"];
    assert_eq!(
        result["result"]["commit"]["message"],
        encode_base64(b"Initial\n")
    );
    let entries = call(&service, "get", json!({"repository":repository,"oid":tree}));
    let names = entries["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        json!([
            encode_base64(b"file"),
            encode_base64(b"file.md"),
            "/g==",
            "/w=="
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    let ref_name = "refs/heads/main";
    let before = service.mock.state()["refs"][ref_name].clone();
    let update = call(
        &service,
        "updateRef",
        json!({"repository":repository,"request":{"ref":ref_name,"expected":before,"oid":oid}}),
    );
    assert_eq!(update["result"]["oid"], *oid);
    assert_eq!(service.mock.state()["refs"][ref_name], *oid);
    assert_eq!(
        service.mock.state()["remotes"]["remote-1"]["refs"][ref_name],
        before
    );
}

#[test]
fn changes_fail_atomically_and_work_is_bounded() {
    let service = create_mock_git_service(MockOptions::default());
    let repo = open(&service);
    let before = service.mock.state();
    for path in [
        b"".as_slice(),
        b"/absolute",
        b"ends/",
        b"a//b",
        b"a/../b",
        b".GiT",
        b"x\0y",
        b"x\\y",
    ] {
        assert_eq!(
            commit(&service, &repo, vec![put(path)])["error"]["code"],
            "invalid-request"
        );
    }
    let missing = json!({"action":"delete","path":encode_base64(b"missing")});
    assert_eq!(
        commit(&service, &repo, vec![put(b"one"), missing])["error"]["code"],
        "not-found"
    );
    let mut broken = put(b"one");
    broken["path"] = "QQ".into();
    assert_eq!(
        commit(&service, &repo, vec![broken])["error"]["code"],
        "invalid-request"
    );
    let deep = format!("{}file", "x/".repeat(64));
    let many: Vec<Value> = (0..1024)
        .map(|i| put(format!("{i}/{}{i}", "x/".repeat(16)).as_bytes()))
        .collect();
    for changes in [vec![put(deep.as_bytes())], vec![put(b"a"); 1025], many] {
        assert_eq!(
            commit(&service, &repo, changes)["error"]["code"],
            "too-large"
        );
    }
    let huge = call(&service, "open", json!({"source":"x".repeat(4*1024*1024)}));
    assert_eq!(huge["error"]["code"], "too-large");
    assert_eq!(service.mock.state(), before);
}

#[test]
fn cursor_binds_limit_omission_owner_and_snapshot() {
    let mut service =
        create_mock_git_service(MockOptions::default().with_override("git", json!({"pageSize":1})));
    let first = open(&service);
    let second = open(&service);
    let page = call(&service, "refs", json!({"repository":first}));
    let cursor = &page["result"]["next"];
    for invalid in [
        json!({"repository":second,"cursor":cursor}),
        json!({"repository":first,"cursor":cursor,"limit":1}),
        json!({"repository":first,"cursor":"c1:0"}),
    ] {
        assert_eq!(
            call(&service, "refs", invalid)["error"]["code"],
            "invalid-cursor"
        );
    }
    let tip = &page["result"]["entries"][0]["oid"];
    let result = call(&service, "get", json!({"repository":first,"oid":tip}));
    let tree = &result["result"]["commit"]["tree"];
    let bound = call(
        &service,
        "get",
        json!({"repository":first,"oid":tree,"cursor":cursor}),
    );
    assert_eq!(bound["error"]["code"], "invalid-cursor");
    let missing_parent = call(
        &service,
        "createCommit",
        json!({"repository":first,
        "request":{"parent":"f".repeat(40),"message":"missing","changes":[put(b"x")]}}),
    );
    assert_eq!(missing_parent["error"]["code"], "not-found");
    let continuation = call(
        &service,
        "refs",
        json!({"repository":first,"cursor":cursor}),
    );
    assert!(continuation["result"]["next"].is_null());
    assert_eq!(
        continuation["result"]["entries"][0]["ref"],
        "refs/tags/v0.1"
    );
    service.on_capability_revoked("client", Some("git"));
    assert_eq!(
        call(&service, "refs", json!({"repository":first}))["error"]["code"],
        "invalid-handle"
    );
    service.mock.reset();
    assert_eq!(service.mock.state()["counters"]["cursor"], 0);
}

#[test]
fn repeated_in_flight_id_causes_one_effect_per_window_and_no_late_reply() {
    let mut service = create_mock_git_service(MockOptions {
        latency_ms: 10,
        ..Default::default()
    });
    let request = json!({"type":"git.open","id":"same"});
    for window in ["first", "first", "second"] {
        assert!(service.dispatch(window, &request).is_empty());
    }
    assert_eq!(service.mock.state()["counters"]["handle"], 2);
    service.on_permission_revoked("first");
    let events = service.mock.advance_by(10);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].window_id, "second");
    assert_eq!(events[0].message["result"]["repository"], "repo-2");
}

#[test]
fn capacity_and_git_reference_rules_are_enforced_before_effects() {
    let service = create_mock_git_service(MockOptions::default());
    let repo = open(&service);
    for name in [
        ".hidden",
        "non..linear",
        "empty//part",
        "suffix.lock/child",
        "a@{b",
        "wild*",
        "ctrl\u{7f}",
        "trailing.",
    ] {
        let reply = call(
            &service,
            "fetch",
            json!({"repository":repo,"remote":"remote-1","ref":format!("refs/heads/{name}")}),
        );
        assert_eq!(reply["error"]["code"], "invalid-request");
    }
    for _ in 1..1024 {
        assert!(open(&service).is_string());
    }
    assert_eq!(call(&service, "open", json!({}))["error"]["code"], "busy");
}
