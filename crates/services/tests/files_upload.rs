//! NAP-UPLOAD protocol, replay, ownership and asynchronous progress.

use kehto_runtime::ServiceHandler;
use kehto_services::{
    UploadInfo, UploadInfoProvider, UploadRailInfo, UploadRequest, UploadResult,
    UploadServiceOptions, UploadState, UploadStatus, Uploader, UploaderContext,
    create_upload_service,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn deliver(service: &mut impl ServiceHandler, window: &str, message: Value) -> Vec<Value> {
    let mut messages = vec![];
    service.handle_message(window, &message, &mut |v| messages.push(v));
    messages
}

fn upload(id: &str, request: Value) -> Value {
    json!({"type":"upload.upload","id":id,"request":request,"windowId":"impostor"})
}

fn query(key: &str) -> Value {
    json!({"type":"upload.status","id":"query","uploadId":key})
}

#[derive(Default, Clone)]
struct Deferred {
    pending: Arc<Mutex<Vec<UploaderContext>>>,
    cancelled: Arc<Mutex<Vec<String>>>,
}

impl Deferred {
    fn latest(&self) -> UploaderContext {
        self.pending.lock().unwrap().last().unwrap().clone()
    }
}

impl Uploader for Deferred {
    fn upload(
        &mut self,
        request: &UploadRequest,
        context: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        self.pending.lock().unwrap().push(context.clone());
        if let Some("error") = request.rail.as_deref() {
            return Err("unsupported rail".into());
        }
        Ok(UploadResult::new("memory", UploadState::Uploading))
    }
    fn cancel(&mut self, id: &str) {
        self.cancelled.lock().unwrap().push(id.into());
    }
}

fn progress(sent: u64) -> UploadStatus {
    let mut report = UploadStatus::new(UploadResult::new("memory", UploadState::Uploading));
    report.result.upload_id = "spoof".to_string();
    report.bytes_sent = Some(sent);
    report.bytes_total = Some(120);
    report
}

#[test]
fn disclosure_policy_and_migration_are_independent() {
    let backend = Deferred::default();
    let mut options = UploadServiceOptions::new(backend.clone());
    options.upload_info = UploadInfoProvider::Dynamic(Box::new(|context| {
        if context.window_id == "owner" {
            Ok(UploadInfo {
                rails: vec![UploadRailInfo {
                    rail: "memory".into(),
                    enabled: true,
                    returns: Some(vec!["https".into()]),
                }],
                max_bytes: Some(20),
                mime_types: Some(vec!["image/png".into()]),
            })
        } else {
            Err("policy unavailable".into())
        }
    }));
    options.policy = Some(Box::new(|window, request| {
        if window != "owner" {
            return Err("policy denied".into());
        }
        if request.data.len() > 20 {
            return Err("file too large".into());
        }
        assert!(request.filename.is_none());
        Ok(())
    }));
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let log = warnings.clone();
    let mut service = create_upload_service(options)
        .with_warning_sink(move |m| log.lock().unwrap().push(m.to_string()));
    assert_eq!(service.descriptor().name, "upload");
    let info = json!({"type":"upload.info","id":"i"});
    let answer = deliver(&mut service, "owner", info.clone());
    assert_eq!(answer[0]["info"]["maxBytes"], 20);
    assert_eq!(answer[0]["info"]["mimeTypes"], json!(["image/png"]));
    assert_eq!(
        deliver(&mut service, "other", info),
        [
            json!({"type":"upload.info.result","id":"i","info":{"rails":[]},"error":"policy unavailable"})
        ]
    );
    let request = upload("u", json!({"data":[137,80,78,71],"filename":""}));
    assert_eq!(
        deliver(&mut service, "other", request.clone())[0]["error"],
        "policy denied"
    );
    assert_eq!(
        deliver(
            &mut service,
            "owner",
            upload("big", json!({"data":vec![1;21]}))
        )[0]["error"],
        "file too large"
    );
    assert!(warnings.lock().unwrap().is_empty());
    let accepted = deliver(&mut service, "owner", request);
    let id = accepted[0]["result"]["uploadId"].as_str().unwrap();
    assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 4);
    assert_eq!(backend.latest().window_id, "owner");
    assert_eq!(
        deliver(&mut service, "other", query(id))[0]["error"],
        "unknown upload"
    );
    let response = deliver(&mut service, "owner", query(id));
    assert!(response[0]["status"]["updatedAt"].as_u64().unwrap() > 0);
    assert_eq!(
        deliver(
            &mut service,
            "owner",
            upload("f", json!({"data":[],"rail":"error"}))
        )[0]["error"],
        "unsupported rail"
    );
    assert!(backend.latest().signal.aborted());
    let messages = warnings.lock().unwrap();
    assert_eq!(messages.len(), 1);
    for marker in [
        "FW-UPLOAD-LEGACY-001",
        "RuntimeAdapter.permissions",
        "Uploader::plan_upload",
        "once per service instance",
    ] {
        assert!(messages[0].contains(marker));
    }
}

#[test]
fn progress_is_bounded_stamped_and_cannot_reopen_a_finished_upload() {
    let backend = Deferred::default();
    let mut options = UploadServiceOptions::new(backend.clone());
    options.generate_id = Box::new(|| "transfer".into());
    options.now = Box::new(|| 1640995200000);
    let mut service = create_upload_service(options);
    let request = upload("id", json!({"data":[1,2,3]}));
    let result = deliver(&mut service, "w", request.clone());
    assert_eq!(result[0]["result"]["status"], "uploading");
    assert_eq!(
        deliver(&mut service, "w", request.clone())[0]["error"],
        "duplicate request id"
    );
    assert_eq!(
        deliver(&mut service, "other", request)[0]["error"],
        "upload id unavailable"
    );

    let ctx = backend.latest();
    ctx.on_status(progress(1));
    let messages = deliver(&mut service, "w", query("transfer"));
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["type"], "upload.status.changed");
    assert_eq!(messages[0]["status"], messages[1]["status"]);
    assert_eq!(messages[0]["status"]["uploadId"], "transfer");
    assert_eq!(messages[0]["status"]["updatedAt"], 1640995200000_u64);
    assert!(messages[0].get("id").is_none());
    for i in 2..120 {
        ctx.on_status(progress(i));
    }
    let complete = UploadResult::complete("memory", "https://example.com/image", &[1, 2, 3]);
    ctx.on_status(UploadStatus::new(complete));
    ctx.on_status(progress(3));
    let mut statuses = vec![];
    service.drain_messages(&mut |window, report| {
        assert_eq!(window, "w");
        statuses.push(report);
    });
    assert_eq!(statuses.len(), 64);
    assert_eq!(statuses.last().unwrap()["status"]["status"], "complete");
    ctx.on_status(progress(4));
    assert_eq!(
        deliver(&mut service, "w", query("transfer"))[0]["status"]["status"],
        "complete"
    );
}

#[test]
fn revocation_and_teardown_abort_only_owned_transfers() {
    let backend = Deferred::default();
    let mut service = create_upload_service(UploadServiceOptions::new(backend.clone()));
    let request = upload("a", json!({"data":[]}));
    deliver(&mut service, "x", request.clone());
    let x = backend.latest();
    deliver(&mut service, "y", request.clone());
    let y = backend.latest();
    service.on_capability_revoked("x", Some("unrelated"));
    assert!(!x.signal.aborted());
    service.on_capability_revoked("x", Some("upload:write"));
    x.on_status(progress(0));
    assert!(x.signal.aborted());
    assert!(!y.signal.aborted());
    assert_eq!(
        deliver(&mut service, "x", request.clone())[0]["error"],
        "duplicate request id"
    );
    service.on_permission_revoked("y");
    assert!(y.signal.aborted());
    assert_eq!(
        deliver(&mut service, "y", query(&y.upload_id))[0]["error"],
        "unknown upload"
    );
    service.on_window_destroyed("x");
    assert!(
        deliver(&mut service, "x", request.clone())[0]["result"]["ok"]
            .as_bool()
            .unwrap()
    );
    let replacement = backend.latest();
    service.on_unregistered();
    assert!(replacement.signal.aborted());
    assert_eq!(backend.cancelled.lock().unwrap().len(), 3);
    deliver(&mut service, "y", request);
    drop(service);
    assert!(backend.latest().signal.aborted());
}

#[test]
fn invalid_requests_are_retired_before_backend_execution() {
    let backend = Deferred::default();
    let mut options = UploadServiceOptions::new(backend.clone());
    options.max_bytes = 4;
    let mut service = create_upload_service(options);
    for id in ["".to_string(), "a".repeat(257)] {
        assert!(deliver(&mut service, "w", upload(&id, json!({"data":[]}))).is_empty());
    }
    for (i, bad) in [
        json!({"data":"AQ=="}),
        json!({"data":[1,2,3,4,5]}),
        json!({"data":[256]}),
        json!({"data":[],"rail":7}),
        json!({"data":[],"filename":"unsafe\r\n"}),
        json!({"data":[],"noTransform":1}),
        json!({"data":[],"mimeType":"m".repeat(257)}),
        json!({"data":[],"metadata":[]}),
    ]
    .into_iter()
    .enumerate()
    {
        let request = upload(&i.to_string(), bad);
        assert_eq!(
            deliver(&mut service, "w", request.clone())[0]["error"],
            "invalid request"
        );
        assert_eq!(
            deliver(&mut service, "w", request)[0]["error"],
            "duplicate request id"
        );
    }
    assert!(backend.pending.lock().unwrap().is_empty());
    for i in 0..4096 {
        assert_eq!(
            deliver(&mut service, "quota", upload(&i.to_string(), Value::Null))[0]["error"],
            "invalid request"
        );
    }
    assert_eq!(
        deliver(
            &mut service,
            "quota",
            upload("exhausted", json!({"data":[]}))
        )[0]["error"],
        "upload request limit reached"
    );
}

struct Fabricated;

impl Uploader for Fabricated {
    fn upload(
        &mut self,
        request: &UploadRequest,
        ctx: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        let mut result =
            UploadResult::complete("memory", "https://example.com/file", &request.data);
        match request.rail.as_deref().unwrap() {
            "primary" => result.url = Some("file:///private".into()),
            "fallback" => result.fallback_urls = Some(vec!["https://a:b@example.com".into()]),
            "tags" => result.nip94 = Some(vec![vec!["url".into(), "data:text/plain,test".into()]]),
            "hash" => result.sha256 = None,
            "changed" => result.sha256 = Some("0".repeat(64)),
            "push" => {
                let mut invalid = progress(1);
                invalid.result.url = Some("#invalid".into());
                ctx.on_status(invalid);
            }
            _ => panic!("unexpected case"),
        }
        Ok(result)
    }
}

#[test]
fn rejects_unsafe_download_urls_and_unverified_transforms() {
    let mut service = create_upload_service(UploadServiceOptions::new(Fabricated));
    for case in ["primary", "fallback", "tags", "hash", "changed"] {
        let messages = deliver(
            &mut service,
            "w",
            upload(case, json!({"data":[],"rail":case})),
        );
        assert_eq!(
            messages[0]["error"],
            "server returned invalid upload result"
        );
    }
    let messages = deliver(
        &mut service,
        "w",
        upload("push", json!({"data":[],"rail":"push"})),
    );
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["result"]["ok"], true);
}

#[test]
fn typed_upload_request_round_trips_without_nulls_and_invalid_final_status_fails_closed() {
    let request = UploadRequest {
        data: vec![0, 1, 2, 255],
        ..Default::default()
    };
    assert_eq!(json!(request), json!({"data":[0,1,2,255]}));
    let backend = Deferred::default();
    let mut service = create_upload_service(UploadServiceOptions::new(backend.clone()));
    let accepted = deliver(&mut service, "w", upload("a", json!(request)));
    assert_eq!(accepted[0]["result"]["status"], "uploading");
    let ctx = backend.latest();
    let mut result = UploadResult::complete("memory", "https://example.com/image", &request.data);
    result.size = Some(5);
    ctx.on_status(UploadStatus::new(result));
    let messages = deliver(&mut service, "w", query(&ctx.upload_id));
    assert_eq!(messages[0]["type"], "upload.status.changed");
    assert_eq!(messages[0]["status"]["status"], "failed");
    assert_eq!(messages[0]["status"], messages[1]["status"]);
    assert!(messages[0]["status"].get("url").is_none());
}

#[test]
fn terminal_callback_before_upload_returns_cannot_be_overwritten_by_progress() {
    struct Quick;
    impl Uploader for Quick {
        fn upload(
            &mut self,
            request: &UploadRequest,
            ctx: &mut UploaderContext,
        ) -> Result<UploadResult, String> {
            ctx.on_status(UploadStatus::new(UploadResult::complete(
                "memory",
                "https://example.com/image",
                &request.data,
            )));
            Ok(UploadResult::new("memory", UploadState::Uploading))
        }
    }
    let mut service = create_upload_service(UploadServiceOptions::new(Quick));
    let messages = deliver(&mut service, "w", upload("a", json!({"data":[1]})));
    assert_eq!(messages[0]["status"]["status"], "complete");
    assert_eq!(messages[1]["result"]["status"], "complete");
}
