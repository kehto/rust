//! NAP-HASHTREE draft 73 at 67997706. These tests complement the web
//! transcripts with endpoint isolation, quotas and simulated clock changes.

use kehto_mocks::{
    MockOptions, MockService, create_mock_git_service, create_mock_hashtree_service, linux_distros,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn service(options: Value) -> MockService {
    create_mock_hashtree_service(MockOptions::default().with_override("hashtree", options))
}

fn invoke(s: &MockService, window: &str, op: &str, mut fields: Value) -> Value {
    fields["type"] = format!("hashtree.{op}").into();
    fields["id"] = "check".into();
    s.dispatch(window, &fields).remove(0)
}

fn request(s: &MockService, op: &str, payload: Value) -> Value {
    invoke(s, "one", op, json!({"request":payload}))["result"].clone()
}

fn image() -> Value {
    linux_distros()[0]["sha256"].clone()
}

fn export(s: &MockService, window: &str) -> Value {
    invoke(s, window, "exportFiles", json!({"request":{"ref":image()}}))["ack"].clone()
}

#[test]
fn pins_file_sets_and_jobs_are_isolated_by_endpoint() {
    let mut s = service(json!({"autoAdvanceMs":10}));
    let pin = json!({"request":{"ref":image()}});
    invoke(&s, "one", "pin", pin.clone());
    assert_eq!(invoke(&s, "two", "pins", json!({}))["pins"], json!([]));
    let absent = invoke(&s, "two", "unpin", json!({"ref":image()}));
    assert_eq!(absent["result"]["error"], "not-found");
    invoke(&s, "two", "pin", pin);
    let fs = invoke(&s, "one", "pickFiles", json!({}))["result"]["fileSet"].clone();
    let first = export(&s, "one")["jobId"].clone();
    let other = export(&s, "two")["jobId"].clone();
    assert_eq!(
        invoke(&s, "two", "cancel", json!({"jobId":first}))["error"],
        "job-not-found"
    );
    s.on_capability_revoked("one", Some("hashtree"));
    assert_eq!(
        invoke(&s, "one", "job", json!({"jobId":first}))["error"],
        "job-not-found"
    );
    assert_eq!(invoke(&s, "one", "pins", json!({}))["pins"], json!([]));
    let denied = invoke(
        &s,
        "one",
        "importFiles",
        json!({"request":{"runtimeFileSetId":fs["runtimeFileSetId"]}}),
    );
    assert_eq!(denied["ack"]["error"], "not-found");
    assert_eq!(
        invoke(&s, "two", "pins", json!({}))["pins"][0]["ref"],
        image()
    );
    let sent = s.mock.advance_by(20);
    assert_eq!(sent.len(), 2);
    for push in sent {
        assert_eq!(push.window_id, "two");
        assert_eq!(push.message["jobId"], other);
        assert!(push.message.get("id").is_none());
    }
}

#[test]
fn clock_orders_simultaneous_events_and_retires_timers() {
    let s = service(json!({"autoAdvanceMs":10,"jobSteps":3}));
    for _ in 0..3 {
        assert_eq!(export(&s, "one")["state"], "queued");
    }
    assert!(s.mock.advance_by(9).is_empty());
    let events = s.mock.advance_by(1);
    let jobs: Vec<_> = events
        .iter()
        .map(|event| event.message["jobId"].as_str().unwrap())
        .collect();
    assert_eq!(jobs, ["ht-1", "ht-2", "ht-3"]);
    assert_eq!(events[0].message["status"]["processedBytes"], 341);
    assert!(s.fail_job("ht-1", Some("fetch-failed")));
    let cancelled = invoke(&s, "one", "cancel", json!({"jobId":"ht-2"}));
    assert_eq!(cancelled["status"]["state"], "cancelled");
    assert!(s.advance_job(Some("ht-3")));
    let sent = s.mock.advance_by(100);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].message["type"], "hashtree.done");
    assert_eq!(sent[0].message["jobId"], "ht-3");
    assert_eq!(s.mock.state()["timers"], json!({}));
    export(&s, "one");
    s.mock.reset();
    assert!(s.mock.advance_by(20).is_empty());
    assert!(s.mock.sent().is_empty());
    assert_eq!(s.mock.state()["jobs"], json!({}));
    assert!(s.mock.state().get("_digests").is_none());
    let git = create_mock_git_service(MockOptions::default());
    assert!(!git.advance_job(None));
    assert!(!git.fail_job("ht-1", None));
}

#[test]
fn scripted_picker_and_import_completion_work_without_a_timer() {
    let s = service(json!({}));
    let selection = json!({"runtimeFileSetId":"chosen","files":[],"totalBytes":0});
    s.set_next_pick(selection.clone());
    assert_eq!(
        invoke(&s, "one", "pickFiles", json!({}))["result"]["fileSet"],
        selection
    );
    let reply = invoke(
        &s,
        "one",
        "importFiles",
        json!({"request":{"runtimeFileSetId":"chosen"}}),
    );
    assert_eq!(reply["ack"]["state"], "queued");
    assert!(s.mock.advance_by(100).is_empty());
    assert!(s.advance_job(None));
    assert!(s.advance_job(None));
    assert!(!s.advance_job(None));
    let job = invoke(&s, "one", "job", json!({"jobId":reply["ack"]["jobId"]}));
    assert_eq!(job["status"]["state"], "complete");
    assert_eq!(job["status"]["processedBytes"], 0);
}

#[test]
fn malformed_tree_writes_and_oversized_batches_are_atomic() {
    let s = service(json!({"capabilities":{"maxWriteBytes":2}}));
    let before = s.mock.state();
    let leaf = json!({"path":"path","data":[1]});
    let child = json!({"path":"path/child","data":[2]});
    for entries in [
        json!([leaf, leaf]),
        json!([leaf, child]),
        json!([child, leaf]),
    ] {
        let result = request(&s, "putTree", json!({"entries":entries}));
        assert_eq!(result["error"], "invalid-tree");
    }
    for entries in [
        json!([{"path":"file","data":[1,2,3]}]),
        json!(vec![Value::Null; 4097]),
    ] {
        assert_eq!(
            request(&s, "putTree", json!({"entries":entries}))["error"],
            "too-large"
        );
    }
    for filename in ["../bad", "/root", "folder/file", "a\\b"] {
        let reply = request(
            &s,
            "putBytes",
            json!({"data":[9],"options":{"filename":filename}}),
        );
        assert_eq!(reply["error"], "invalid-path");
    }
    let bad_mode = request(
        &s,
        "putBytes",
        json!({"data":[9],"options":{"visibility":"unknown"}}),
    );
    assert_eq!(bad_mode["error"], "unsupported-visibility");
    assert!(
        s.dispatch(
            "one",
            &json!({"type":"hashtree.putBytes","request":{"data":[9]}})
        )
        .is_empty()
    );
    assert_eq!(s.mock.state(), before);
}

#[test]
fn root_validation_excludes_secrets_and_unsafe_names_from_events() {
    let s = service(json!({}));
    let cid = json!({"hash":image()});
    for (fields, error) in [
        (json!({"treeName":"a/../b","cid":cid}), "invalid-path"),
        (
            json!({"treeName":"a","cid":{"hash":image(),"key":"bad"}}),
            "invalid-cid",
        ),
        (
            json!({"treeName":"a","cid":cid,"visibility":"link-visible","shareSecret":"bad"}),
            "invalid-request",
        ),
    ] {
        assert_eq!(request(&s, "publishRoot", fields)["error"], error);
    }
    assert_eq!(s.mock.state()["counters"]["root"], 0);
    let key = "c".repeat(64);
    let root = request(
        &s,
        "publishRoot",
        json!({"treeName":"docs/2026","cid":cid,"visibility":"link-visible","shareSecret":key}),
    );
    assert!(!root["event"].to_string().contains(&key));
    assert!(
        root["ref"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/docs%2F2026#k={key}"))
    );
    let bad_user = service(json!({"userPubkey":"invalid"}));
    assert_eq!(
        request(
            &bad_user,
            "publishRoot",
            json!({"treeName":"docs","cid":cid})
        )["error"],
        "not-signed-in"
    );
}

#[test]
fn bounded_exports_never_return_silent_partial_file_sets() {
    let s = service(json!({}));
    let tree = |cid: &Value| {
        let entries: Vec<_> = (0..64)
            .map(|i| json!({"path":format!("entry-{i}"),"cid":cid}))
            .collect();
        request(&s, "putTree", json!({"entries":entries}))["cid"].clone()
    };
    let files = tree(&json!({"hash":image()}));
    let folders = tree(&files);
    let listing = invoke(&s, "one", "list", json!({"ref":folders["nhash"]}));
    assert_eq!(listing["result"]["entries"].as_array().unwrap().len(), 64);
    let oversized = invoke(
        &s,
        "one",
        "exportFiles",
        json!({"request":{"ref":folders["nhash"]}}),
    );
    assert_eq!(oversized["ack"]["error"], "too-large");
    assert_eq!(s.mock.state()["fileSets"], json!({}));
    for _ in 0..128 {
        assert_eq!(export(&s, "one")["ok"], true);
    }
    assert_eq!(export(&s, "one")["error"], "quota-exceeded");
    assert!(s.fail_job("ht-1", None));
    assert_eq!(export(&s, "one")["ok"], true);
}
