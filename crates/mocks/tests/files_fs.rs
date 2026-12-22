//! Exercise the NAP-FS path model, authorization, revision checks and watch lifecycle.
use kehto_mocks::{MockOptions, MockService, create_mock_fs_service, create_mock_upload_service};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn service(options: Value) -> MockService {
    create_mock_fs_service(MockOptions::default().with_override("fs", options))
}

fn request(fs: &MockService, op: &str, mut fields: Value) -> Value {
    fields["type"] = json!(format!("fs.{op}"));
    fields["id"] = json!("q");
    fs.dispatch("owner", &fields).remove(0)
}

fn error(fs: &MockService, op: &str, fields: Value, error: &str) {
    assert_eq!(
        request(fs, op, fields),
        json!({"type":format!("fs.{op}.result"),"id":"q","error":error})
    );
}

#[test]
fn rejects_ambiguous_virtual_paths_and_normalizes_before_lookup() {
    let fs = service(json!({}));
    for path in [
        "",
        "relative",
        "/downloads/../hidden",
        "/downloads//a",
        "/downloads/a/",
        "/downloads/.",
        "/downloads/\u{202e}secret",
        "/downloads/a\u{7f}",
        "/downloads/C:drive",
        "/file:/etc",
        "/a\\b",
    ] {
        error(&fs, "stat", json!({"path":path}), "invalid-path");
        assert!(!fs.write_file(path, b""));
    }
    error(&fs, "list", json!({"path":"/"}), "not-found");
    error(
        &fs,
        "stat",
        json!({"path":"/downloads-private/iso"}),
        "not-found",
    );
    assert!(fs.write_file("/downloads/cafe\u{301}", b"a"));
    assert_eq!(fs.read_file("/downloads/café").unwrap(), b"a");
    let file = request(&fs, "stat", json!({"path":"/downloads/cafe\u{301}"}));
    assert_eq!(file["metadata"]["path"], "/downloads/café");
    assert!(fs.write_file("/downloads/%2F", b"literal"));
    assert!(fs.read_file("/downloads//").is_none());
    assert_eq!(fs.read_file("/downloads/%2F").unwrap(), b"literal");
}

#[test]
fn malformed_bytes_modes_and_preconditions_are_atomic() {
    let fs = service(json!({"limits":{"maxWriteBytes":3,"maxReadBytes":2}}));
    let path = "/downloads/note";
    error(&fs, "write", json!({"path":"/","data":""}), "invalid-path");
    error(
        &fs,
        "write",
        json!({"path":"/downloads/iso","data":""}),
        "not-a-file",
    );
    error(
        &fs,
        "write",
        json!({"path":"/downloads/README.txt/no","data":""}),
        "not-a-directory",
    );
    error(
        &fs,
        "write",
        json!({"path":"/downloads/dir/no","data":""}),
        "not-found",
    );
    error(
        &fs,
        "write",
        json!({"path":path,"data":"YWJjZA=="}),
        "too-large",
    );
    for data in ["AA", "AB==", "a-b_", "A A=", "AA==\n"] {
        error(
            &fs,
            "write",
            json!({"path":path,"data":data}),
            "invalid-data",
        );
    }
    assert!(fs.write_file(path, b"xyz"));
    for opts in [
        json!({"mode":"bad"}),
        json!({"mode":"patch"}),
        json!({"mode":"patch","offset":-1}),
        json!({"offset":0}),
    ] {
        error(
            &fs,
            "write",
            json!({"path":path,"data":"YQ==","options":opts}),
            "invalid-data",
        );
    }
    for opts in [json!({"ifAbsent":true}), json!({"ifRevision":"r9"})] {
        error(
            &fs,
            "write",
            json!({"path":path,"data":"YQ==","options":opts}),
            "conflict",
        );
    }
    error(
        &fs,
        "write",
        json!({"path":path,"data":"YQ==","options":{"mode":"patch","offset":u64::MAX}}),
        "too-large",
    );
    assert_eq!(fs.read_file(path).unwrap(), b"xyz");
    assert_eq!(
        request(&fs, "stat", json!({"path":path}))["metadata"]["revision"],
        "r101"
    );
    error(
        &fs,
        "read",
        json!({"path":path,"options":{"length":3}}),
        "too-large",
    );
    error(
        &fs,
        "read",
        json!({"path":path,"options":{"offset":-1}}),
        "invalid-data",
    );
    error(&fs, "read", json!({"path":"/downloads"}), "not-a-file");
    let result = request(&fs, "read", json!({"path":path,"options":{"offset":10}}));
    assert_eq!(
        result["result"],
        json!({"offset":10,"size":3,"bytesRead":0,"eof":true,"data":""})
    );
}

#[test]
fn recursive_mutations_reject_collisions_and_invalid_parents() {
    let fs = service(json!({}));
    let project = "/downloads/path";
    let nested = "/downloads/path/files";
    error(&fs, "mkdir", json!({"path":nested}), "not-found");
    assert!(
        request(
            &fs,
            "mkdir",
            json!({"path":nested,"options":{"recursive":true}})
        )["error"]
            .is_null()
    );
    error(&fs, "mkdir", json!({"path":nested}), "already-exists");
    error(
        &fs,
        "mkdir",
        json!({"path":"/downloads/README.txt/a"}),
        "not-a-directory",
    );
    error(&fs, "remove", json!({"path":project}), "conflict");
    error(
        &fs,
        "remove",
        json!({"path":"/downloads","recursive":true}),
        "policy-denied",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":project,"toPath":nested}),
        "already-exists",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":project,"toPath":"/downloads/path/inside"}),
        "conflict",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":project,"toPath":"/media/a"}),
        "unsupported",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":project,"toPath":"/outside"}),
        "unsupported",
    );
    assert!(
        request(
            &fs,
            "move",
            json!({"fromPath":project,"toPath":"/downloads/z"})
        )["error"]
            .is_null()
    );
    assert!(fs.write_file("/downloads/a", b"test"));
    let entries = request(&fs, "list", json!({"path":"/downloads"}))["entries"].clone();
    assert_eq!(entries[2]["name"], "z");
    assert_eq!(entries[3]["name"], "a");
    error(
        &fs,
        "list",
        json!({"path":"/downloads/a"}),
        "not-a-directory",
    );
}

#[test]
fn hidden_mounts_constrain_recursion_and_prevent_watch_disclosure() {
    let fs = service(json!({"roots":[
        {"path":"/downloads","permissions":["list","read","write","create","delete","watch"]},
        {"path":"/downloads/iso/SHA256SUMS","permissions":[]},
        {"path":"invalid","permissions":["read","write"]},
        {"path":"/downloads/separate","permissions":["create"]}
    ]}));
    let roots = request(&fs, "info", json!({}))["info"]["roots"].clone();
    assert_eq!(roots.as_array().unwrap().len(), 3);
    let watch = request(
        &fs,
        "watch",
        json!({"path":"/downloads","options":{"recursive":true}}),
    );
    assert_eq!(watch["watchId"], "fs-watch-1");
    let count = fs.mock.sent().len();
    assert!(fs.write_file("/downloads/iso/SHA256SUMS", b"host"));
    assert_eq!(fs.mock.sent().len(), count);
    error(
        &fs,
        "read",
        json!({"path":"/downloads/iso/SHA256SUMS"}),
        "permission-denied",
    );
    error(
        &fs,
        "remove",
        json!({"path":"/downloads/iso","recursive":true}),
        "policy-denied",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":"/downloads/iso","toPath":"/downloads/new"}),
        "policy-denied",
    );
    error(
        &fs,
        "mkdir",
        json!({"path":"/downloads/separate/dir","options":{"recursive":true}}),
        "policy-denied",
    );
    error(
        &fs,
        "read",
        json!({"path":"/media/avatars/alice.png"}),
        "not-found",
    );
    let listing = request(&fs, "list", json!({"path":"/downloads/iso"}));
    assert_eq!(listing["entries"].as_array().unwrap().len(), 8);
    assert_eq!(fs.read_file("/downloads/iso/SHA256SUMS").unwrap(), b"host");
}

#[test]
fn watches_follow_move_source_and_window_lifecycle() {
    let mut fs = service(json!({}));
    request(&fs, "watch", json!({"path":"/downloads/iso"}));
    request(&fs, "watch", json!({"path":"/downloads"}));
    fs.dispatch(
        "other",
        &json!({"type":"fs.watch","id":"other","path":"/media"}),
    );
    assert!(fs.write_file("/downloads/iso/f", b"x"));
    let sent = fs.mock.sent();
    assert_eq!(
        sent.last().unwrap().message["change"]["watchId"],
        "fs-watch-1"
    );
    request(
        &fs,
        "move",
        json!({"fromPath":"/downloads/iso/f","toPath":"/downloads/f"}),
    );
    let sent = fs.mock.sent();
    assert_eq!(
        sent[sent.len() - 3].message["change"]["watchId"],
        "fs-watch-1"
    );
    assert_eq!(
        sent[sent.len() - 2].message["change"]["watchId"],
        "fs-watch-2"
    );
    fs.on_window_destroyed("other");
    fs.on_capability_revoked("owner", Some("fs:write"));
    assert_eq!(fs.mock.state()["watches"].as_object().unwrap().len(), 2);
    fs.on_capability_revoked("owner", Some("fs:read"));
    assert_eq!(fs.mock.state()["watches"], json!({}));
    assert!(fs.write_file("/downloads/f", b"updated"));
    assert_eq!(fs.mock.sent().len(), sent.len());
    fs.mock.reset();
    assert!(fs.read_file("/downloads/f").is_none());
    assert!(fs.mock.sent().is_empty());
}

#[test]
fn picker_and_host_controls_are_scoped_and_single_use() {
    let fs = service(json!({}));
    fs.set_next_pick("cancelled");
    error(&fs, "pickFile", json!({}), "cancelled");
    let selection = json!({"entries":[{"path":"/downloads/README.txt","name":"README.txt","kind":"file","permissions":["read"]}]});
    fs.set_next_pick(selection.clone());
    assert_eq!(request(&fs, "pickFile", json!({}))["result"], selection);
    assert_ne!(request(&fs, "pickFile", json!({}))["result"], selection);
    let save = request(
        &fs,
        "pickSaveFile",
        json!({"options":{"suggestedName":"../dangerous"}}),
    );
    assert_eq!(
        save["result"]["entries"][0]["path"],
        "/downloads/export.bin"
    );
    error(
        &fs,
        "pickFile",
        json!({"options":{"permissions":["bogus"]}}),
        "permission-denied",
    );
    assert!(!fs.write_file("/downloads/iso", b""));
    assert!(!fs.write_file("/downloads/missing/file", b""));
    assert!(!fs.advance_upload(None));
    assert!(!fs.fail_upload("upload-1", None));
    let upload = create_mock_upload_service(Default::default());
    upload.set_next_pick("cancelled");
    assert!(upload.mock.state().get("nextPick").is_none());
    assert!(!upload.write_file("/downloads/f", b""));
    assert!(upload.read_file("/downloads/README.txt").is_none());
}

#[test]
fn normalization_collisions_preserve_both_original_objects() {
    let fs = service(json!({}));
    assert!(fs.write_file("/downloads/café", b"old"));
    error(
        &fs,
        "mkdir",
        json!({"path":"/downloads/cafe\u{301}"}),
        "conflict",
    );
    error(
        &fs,
        "move",
        json!({"fromPath":"/downloads/iso","toPath":"/downloads/cafe\u{301}"}),
        "conflict",
    );
    assert_eq!(fs.read_file("/downloads/café").unwrap(), b"old");
    assert!(fs.read_file("/downloads/iso/SHA256SUMS").is_some());
}

#[test]
fn directory_move_cannot_construct_an_overdeep_fixture() {
    let fs = service(json!({}));
    let parent = format!("/downloads{}", "/a".repeat(126));
    request(
        &fs,
        "mkdir",
        json!({"path":parent,"options":{"recursive":true}}),
    );
    error(
        &fs,
        "move",
        json!({"fromPath":"/downloads/iso","toPath":format!("{parent}/deep")}),
        "too-large",
    );
    assert!(fs.read_file("/downloads/iso/SHA256SUMS").is_some());
}

#[test]
fn picker_skips_removed_catalog_entries_and_cannot_expand_root_policy() {
    let fs = service(json!({}));
    let entry = request(&fs, "pickFile", json!({}))["result"]["entries"][0].clone();
    request(&fs, "remove", json!({"path":entry["path"]}));
    assert_ne!(
        request(&fs, "pickFile", json!({}))["result"]["entries"][0],
        entry
    );
    fs.set_next_pick(
        json!({"entries":[{"path":"/media/avatars/alice.png","permissions":["write"]}]}),
    );
    error(&fs, "pickFile", json!({}), "permission-denied");
}

#[test]
fn patch_can_create_a_zero_filled_gap_before_the_written_bytes() {
    let fs = service(json!({}));
    let reply = request(
        &fs,
        "write",
        json!({"path":"/downloads/new","data":"YQ==","options":{"mode":"patch","offset":3}}),
    );
    assert_eq!(reply["result"], json!({"bytesWritten":1,"size":4}));
    assert_eq!(fs.read_file("/downloads/new").unwrap(), b"\0\0\0a");
}
