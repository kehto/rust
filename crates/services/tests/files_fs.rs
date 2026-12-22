//! NAP-FS PR 88 at bd1b9e9, compared with kehto/web at cce65053.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default, Clone)]
struct Fixture {
    events: Arc<Mutex<Vec<FsChangeSink>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

fn change(path: &str) -> FsBackendChange {
    FsBackendChange {
        path: path.into(),
        kind: FsChangeKind::Modified,
        from_path: None,
    }
}

fn file(kind: FsEntryKind) -> FsPickedEntry {
    FsPickedEntry {
        path: "/shared/hello".into(),
        name: "hello".into(),
        kind,
        permissions: vec![FsPermission::Read],
        size: None,
        modified_at: None,
    }
}

fn info() -> FsInfo {
    FsInfo {
        roots: vec![],
        limits: FsLimits {
            max_read_bytes: 8,
            max_write_bytes: 8,
            max_watch_count: Some(1),
            ..Default::default()
        },
    }
}

impl FsBackend for Fixture {
    fn info(&mut self, window: &str) -> FsResult<FsInfo> {
        let mut info = info();
        if window == "constrained" {
            info.limits.max_in_flight_bytes = Some(2);
        }
        if window == "bad-roots" {
            info.roots.push(FsRoot {
                name: "Unsafe".into(),
                permissions: vec![],
                path: "C:\\secret".into(),
                description: None,
            });
        }
        Ok(info)
    }

    fn pick_file(&mut self, _: &str, options: FsPickOptions) -> FsResult<FsPickResult> {
        assert_eq!(options.permissions, Some(vec![FsPermission::Read]));
        Ok(FsPickResult {
            entries: vec![file(FsEntryKind::File)],
        })
    }

    fn pick_files(&mut self, window: &str, _: FsPickOptions) -> FsResult<FsPickResult> {
        let entries = if window == "cancel" {
            vec![]
        } else {
            vec![file(FsEntryKind::File); 2]
        };
        Ok(FsPickResult { entries })
    }

    fn pick_directory(&mut self, _: &str, options: FsPickOptions) -> FsResult<FsPickResult> {
        assert_eq!(
            options.permissions,
            Some(vec![FsPermission::Read, FsPermission::List])
        );
        Ok(FsPickResult {
            entries: vec![file(FsEntryKind::Directory)],
        })
    }

    fn pick_save_file(&mut self, window: &str, options: FsPickOptions) -> FsResult<FsPickResult> {
        assert_eq!(
            options.permissions,
            Some(vec![FsPermission::Write, FsPermission::Create])
        );
        let kind = if window == "wrong-kind" {
            FsEntryKind::Directory
        } else {
            FsEntryKind::File
        };
        Ok(FsPickResult {
            entries: vec![file(kind)],
        })
    }

    fn stat(&mut self, window: &str, path: &str) -> FsResult<FsMetadata> {
        Ok(FsMetadata {
            path: if window == "different" {
                "/secret"
            } else {
                path
            }
            .into(),
            kind: FsEntryKind::File,
            size: Some(5),
            modified_at: None,
            created_at: None,
            permissions: None,
            revision: None,
        })
    }

    fn list(&mut self, _: &str, _: &str) -> FsResult<Vec<FsDirectoryEntry>> {
        Ok(vec![FsDirectoryEntry {
            path: "/shared/hello".into(),
            name: "hello".into(),
            kind: FsEntryKind::File,
            size: Some(5),
            modified_at: None,
        }])
    }

    fn read(&mut self, _: &str, path: &str, options: FsReadOptions) -> FsResult<FsReadResult> {
        let length = options.length.unwrap();
        let data: Vec<u8> = match path {
            "/stalled" => vec![],
            "/oversized" => vec![1; length + 1],
            _ => b"Hello"
                .iter()
                .skip(options.offset as usize)
                .take(length)
                .copied()
                .collect(),
        };
        Ok(FsReadResult {
            data,
            eof: path != "/stalled" && options.offset.saturating_add(length as u64) >= 5,
            size: Some(5),
        })
    }

    fn write(
        &mut self,
        _: &str,
        path: &str,
        data: &[u8],
        options: FsWriteOptions,
    ) -> FsResult<FsWriteResult> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{path}:{}:{:?}", data.len(), options.mode));
        if options.if_revision.is_some() {
            return Err(FsServiceError::Conflict);
        }
        Ok(FsWriteResult {
            size: Some(data.len() as u64),
        })
    }

    fn mkdir(&mut self, _: &str, _: &str, options: FsMkdirOptions) -> FsResult<()> {
        assert!(options.recursive);
        Ok(())
    }

    fn remove(&mut self, _: &str, path: &str, recursive: bool) -> FsResult<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("remove {path} {recursive}"));
        Ok(())
    }

    fn move_path(&mut self, _: &str, from: &str, to: &str) -> FsResult<()> {
        self.calls.lock().unwrap().push(format!("{from}->{to}"));
        Ok(())
    }

    fn watch(
        &mut self,
        _: &str,
        path: &str,
        _: FsWatchOptions,
        on_change: FsChangeSink,
    ) -> FsResult<Box<dyn FsBackendWatch>> {
        on_change(change(path));
        self.events.lock().unwrap().push(on_change);
        let calls = self.calls.clone();
        Ok(Box::new(move || {
            calls.lock().unwrap().push("closed".into())
        }))
    }

    fn close(&mut self) {
        self.calls.lock().unwrap().push("disposed".into());
    }
}

fn request(service: &mut impl ServiceHandler, window: &str, input: Value) -> Value {
    let mut replies = Vec::new();
    service.handle_message(window, &input, &mut |value| replies.push(value));
    assert_eq!(replies.len(), 1);
    replies.pop().unwrap()
}

fn drain(service: &mut impl ServiceHandler) -> Vec<(String, Value)> {
    let mut replies = Vec::new();
    service.drain_messages(&mut |window, value| replies.push((window.into(), value)));
    replies
}

#[test]
fn web_vectors_and_legacy_diagnostic() {
    let fixture: Value = serde_json::from_str(include_str!("files-web.json")).unwrap();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let output = warnings.clone();
    let mut fs = create_fs_service(FsServiceOptions {
        backend: Fixture::default(),
    })
    .with_warning_sink(move |warning| output.lock().unwrap().push(warning.to_owned()));
    assert_eq!(fs.descriptor().name, "fs");
    for case in fixture["fs"].as_array().unwrap() {
        let mut replies = vec![];
        fs.handle_message("sample", &case["request"], &mut |v| replies.push(v));
        assert_eq!(json!(replies), case["replies"], "{}", case["request"]);
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("FW-FS-LEGACY-001"));
    assert!(warnings[0].contains("RuntimeAdapter.permissions"));
    assert!(warnings[0].contains("once per service instance"));
}

#[test]
fn path_and_byte_validation_precede_mutations() {
    let backend = Fixture::default();
    let records = backend.calls.clone();
    let mut fs = create_fs_service(FsServiceOptions { backend });
    for path in [
        "",
        "file:///x",
        "path",
        "/a//b",
        "/a/..",
        "/a/.",
        "/a/",
        "/C:/docs",
        "/a\\b",
        "/a%2fb",
        "/a#x",
        "/a?q",
        "/a\u{202e}jpg",
        "/bad\u{0}path",
    ] {
        let result = request(
            &mut fs,
            "x",
            json!({"type":"fs.write","path":path,"data":""}),
        );
        assert_eq!(
            result,
            json!({"type":"fs.write.result","id":"","error":"invalid-path"})
        );
    }
    for data in ["AA", "eA", "A A==", "AA-_", "AB==", "A===", "!!!="] {
        let result = request(
            &mut fs,
            "x",
            json!({"type":"fs.write","path":"/file","data":data}),
        );
        assert_eq!(result["error"], "invalid-data");
        assert!(result.get("result").is_none());
    }
    for options in [
        json!({"mode":"patch"}),
        json!({"mode":"append","offset":0}),
        json!({"mode":"unknown"}),
    ] {
        let result = request(
            &mut fs,
            "x",
            json!({"type":"fs.write","path":"/file","data":"","options":options}),
        );
        assert_eq!(result["error"], "invalid-data");
    }
    for data in ["YWFhYWFhYWFh", "YWFhYWFhYWFhYQ=="] {
        assert_eq!(
            request(
                &mut fs,
                "x",
                json!({"type":"fs.write","path":"/file","data":data})
            )["error"],
            "too-large"
        );
    }
    assert!(records.lock().unwrap().is_empty());
    let result = request(
        &mut fs,
        "x",
        json!({"type":"fs.write","path":"/e\u{301}","data":"AAECAw==","options":{"mode":"patch","offset":4096}}),
    );
    assert_eq!(result["result"], json!({"bytesWritten":4,"size":4}));
    assert_eq!(
        request(
            &mut fs,
            "x",
            json!({"type":"fs.write","path":"/file","data":"","options":{"ifRevision":"stale"}})
        )["error"],
        "conflict"
    );
    request(
        &mut fs,
        "x",
        json!({"type":"fs.move","fromPath":"/a","toPath":"/b"}),
    );
    request(&mut fs, "x", json!({"type":"fs.remove","path":"/file"}));
    assert_eq!(
        *records.lock().unwrap(),
        [
            "/é:4:Patch",
            "/file:0:Replace",
            "/a->/b",
            "remove /file false"
        ]
    );
}

#[test]
fn validate_read_chunks_picker_and_directory_boundaries() {
    let mut fs = create_fs_service(FsServiceOptions {
        backend: Fixture::default(),
    });
    let result = request(
        &mut fs,
        "x",
        json!({"type":"fs.read","path":"/f","options":{"offset":2,"length":2}}),
    );
    assert_eq!(
        result["result"],
        json!({"offset":2,"bytesRead":2,"data":"bGw=","eof":false,"size":5})
    );
    assert_eq!(
        request(
            &mut fs,
            "x",
            json!({"type":"fs.read","path":"/f","options":{"length":9}})
        )["error"],
        "too-large"
    );
    for path in ["/stalled", "/oversized"] {
        assert_eq!(
            request(&mut fs, "x", json!({"type":"fs.read","path":path}))["error"],
            "io-error"
        );
    }
    assert_eq!(
        request(&mut fs, "bad-roots", json!({"type":"fs.info"}))["error"],
        "io-error"
    );
    assert_eq!(
        request(&mut fs, "different", json!({"type":"fs.stat","path":"/f"}))["error"],
        "io-error"
    );
    assert_eq!(
        request(&mut fs, "x", json!({"type":"fs.list","path":"/other"}))["error"],
        "io-error"
    );
    assert_eq!(
        request(&mut fs, "x", json!({"type":"fs.pickFiles"}))["result"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        request(&mut fs, "cancel", json!({"type":"fs.pickFiles"}))["error"],
        "cancelled"
    );
    assert_eq!(
        request(&mut fs, "x", json!({"type":"fs.pickDirectory"}))["result"]["entries"][0]["kind"],
        "directory"
    );
    assert_eq!(
        request(&mut fs, "wrong-kind", json!({"type":"fs.pickSaveFile"}))["error"],
        "io-error"
    );
    assert_eq!(
        request(
            &mut fs,
            "x",
            json!({"type":"fs.pickSaveFile","options":{"suggestedName":"../a"}})
        )["error"],
        "invalid-path"
    );
    assert_eq!(
        request(
            &mut fs,
            "x",
            json!({"type":"fs.pickSaveFile","options":{"suggestedName":"doc.txt"}})
        )["result"]["entries"][0]["kind"],
        "file"
    );
}

#[test]
fn watched_entries_are_owner_scoped_filtered_and_retired() {
    let backend = Fixture::default();
    let state = backend.clone();
    let mut fs = create_fs_service(FsServiceOptions { backend });
    let watch = json!({"type":"fs.watch","path":"/shared"});
    let id = request(&mut fs, "x", watch.clone())["watchId"].clone();
    assert_eq!(
        request(&mut fs, "x", watch.clone())["error"],
        "quota-exceeded"
    );
    assert_eq!(
        request(
            &mut fs,
            "y",
            json!({"type":"fs.unwatch","id":"f","watchId":id})
        ),
        json!({"type":"fs.unwatch.result","id":"f"})
    );
    assert!(drain(&mut fs).is_empty());
    // Unrelated changes cannot fill the bounded queue and displace valid ones.
    for _ in 0..300 {
        state.events.lock().unwrap()[0](change("/shared-private/hidden"));
    }
    for path in [
        "/shared",
        "/shared/s",
        "/shared/s/z",
        "/shared-secret",
        "/shared/..",
    ] {
        state.events.lock().unwrap()[0](change(path));
    }
    let mut moved = change("/shared/s");
    moved.from_path = Some("/hidden".into());
    state.events.lock().unwrap()[0](moved);
    let collected = drain(&mut fs);
    assert_eq!(collected.len(), 2);
    assert_eq!(
        collected[1],
        (
            "x".into(),
            json!({"type":"fs.changed","change":{"watchId":id,"kind":"modified","path":"/shared/s"}})
        )
    );
    fs.on_capability_revoked("x", Some("theme:read"));
    assert!(state.calls.lock().unwrap().is_empty());
    fs.on_capability_revoked("x", Some("fs:read"));
    state.events.lock().unwrap()[0](change("/shared/late"));
    assert!(drain(&mut fs).is_empty());
    let token = request(
        &mut fs,
        "y",
        json!({"type":"fs.watch","path":"/","options":{"recursive":true}}),
    );
    state.events.lock().unwrap()[1](change("/a/b"));
    assert_eq!(drain(&mut fs).len(), 1);
    request(
        &mut fs,
        "y",
        json!({"type":"fs.unwatch","watchId":token["watchId"]}),
    );
    request(&mut fs, "x", watch.clone());
    fs.on_window_destroyed("x");
    request(&mut fs, "x", watch);
    fs.on_unregistered();
    fs.dispose();
    fs.dispose();
    assert_eq!(
        request(&mut fs, "x", json!({"type":"fs.info"}))["error"],
        "cancelled"
    );
    assert_eq!(
        *state.calls.lock().unwrap(),
        ["closed", "closed", "closed", "closed", "disposed"]
    );
}

#[test]
fn unsupported_operations_are_safe_by_default() {
    struct Empty;
    impl FsBackend for Empty {
        fn info(&mut self, _: &str) -> FsResult<FsInfo> {
            Ok(info())
        }
    }
    let mut fs = create_fs_service(FsServiceOptions { backend: Empty });
    for op in [
        "pickFile",
        "pickFiles",
        "pickDirectory",
        "pickSaveFile",
        "stat",
        "list",
        "read",
        "write",
        "mkdir",
        "remove",
        "move",
        "watch",
    ] {
        let reply = request(
            &mut fs,
            "x",
            json!({"type":format!("fs.{op}"),"path":"/a","data":"","fromPath":"/a","toPath":"/b"}),
        );
        assert_eq!(reply["error"], "unsupported", "{op}");
    }
}

#[test]
fn aggregate_decoded_byte_budget_can_be_lower_than_a_single_operation_limit() {
    let backend = Fixture::default();
    let recorded = backend.calls.clone();
    let mut service = create_fs_service(FsServiceOptions { backend });
    for input in [
        json!({"type":"fs.read","path":"/f","options":{"length":3}}),
        json!({"type":"fs.write","path":"/f","data":"AQID"}),
    ] {
        assert_eq!(
            request(&mut service, "constrained", input)["error"],
            "too-large"
        );
    }
    assert!(recorded.lock().unwrap().is_empty());
    let permitted = request(
        &mut service,
        "constrained",
        json!({"type":"fs.read","path":"/f","options":{"length":2}}),
    );
    assert_eq!(permitted["result"]["bytesRead"], 2);
    assert_eq!(permitted["result"]["data"], "SGU=");
}

#[test]
fn serialized_defaults_preserve_absent_range_and_picker_options() {
    assert_eq!(json!(FsReadOptions::default()), json!({"offset":0}));
    assert_eq!(
        json!(FsWriteOptions::default()),
        json!({"mode":"replace","ifAbsent":false})
    );
    assert_eq!(json!(FsPickOptions::default()), json!({}));
}
