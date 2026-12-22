//! Public HTTP uploader exercised with an in-process signer and recording transport.

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use nostr::{
    event::{Event, FinalizeEvent, UnsignedEvent},
    key::Keys,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const HASH: &str = "3d1f57c984978ef98a18378c8166c1cb8ede02c03eeb6aee7e2f121dfeee3e56";
const NOW: u64 = 1640995200;
const FILE: [u8; 4] = [0, 1, 2, 255];
const BLOB: &str = "https://blob.example/upload";
const NIP: &str = "https://nip.example/upload";

fn rails() -> HttpUploaderRails {
    HttpUploaderRails {
        nip96: Some(RailServerConfig {
            servers: vec![NIP.into()],
        }),
        blossom: Some(RailServerConfig {
            servers: vec!["https://blob.example/".into()],
        }),
    }
}

fn file(rail: &str) -> UploadRequest {
    UploadRequest {
        data: FILE.into(),
        rail: Some(rail.into()),
        ..Default::default()
    }
}

fn ctx() -> UploaderContext {
    UploaderContext::new("upload-1", "sample", |_| {})
}

fn sign(keys: &Keys, template: &Value) -> Value {
    let mut event = template.clone();
    event["pubkey"] = json!(keys.public_key());
    let unsigned: UnsignedEvent = serde_json::from_value(event).unwrap();
    json!(unsigned.finalize(keys).unwrap())
}

fn config(
    fetch: impl Fn(HttpUploadRequest) -> Result<HttpUploadResponse, String> + Send + Sync + 'static,
) -> HttpUploaderOptions {
    let keys = Keys::generate();
    let pubkey = keys.public_key().to_string();
    let mut options =
        HttpUploaderOptions::new(rails(), move |template| Ok(sign(&keys, template)), fetch);
    options.signing_pubkey = Some(pubkey);
    options
}

fn read_event(request: &HttpUploadRequest) -> Value {
    let encoded = request.headers["Authorization"]
        .strip_prefix("Nostr ")
        .unwrap();
    let encoding = if request.url == BLOB {
        URL_SAFE_NO_PAD
    } else {
        STANDARD
    };
    let event: Event = serde_json::from_slice(&encoding.decode(encoded).unwrap()).unwrap();
    event.verify().unwrap();
    json!(event)
}

fn blossom() -> Value {
    json!({"url":format!("https://blob.example/{HASH}"),"sha256":HASH,"size":4})
}

fn nip96() -> Value {
    json!({"status":"success","nip94_event":{"tags":[["url",format!("https://nip.example/{HASH}")],["m","image/png"],["x",HASH],["ox",HASH],["dim","1x2"],["size","4"],["blurhash","LEHV6nWB2yk8pyo0adR*.7kCMdnj"]]}})
}

#[test]
fn web_projection_and_signing_templates_match_pinned_services() {
    let reference: Value = serde_json::from_str(include_str!("files-web.json")).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = events.clone();
    let mut options = config(move |request| {
        let mut event = read_event(&request);
        for field in ["id", "sig", "pubkey"] {
            event.as_object_mut().unwrap().remove(field);
        }
        recorded.lock().unwrap().push(event);
        let body = match request.url.as_str() {
            BLOB => {
                assert_eq!(request.method, "PUT");
                assert_eq!(request.body, FILE);
                blossom()
            }
            NIP => {
                assert_eq!(request.method, "POST");
                assert!(request.body.windows(FILE.len()).any(|bytes| bytes == FILE));
                nip96()
            }
            _ => panic!("transport received a third-party endpoint"),
        };
        Ok(HttpUploadResponse::new(request.url, 201, body))
    });
    options.now = Arc::new(|| NOW);
    options.nip96_payload = Nip96PayloadEncoding::Hex;
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let log = warnings.clone();
    let mut backend = create_http_uploader(options)
        .with_warning_sink(move |m| log.lock().unwrap().push(m.to_string()));
    let mut config = UploadServiceOptions::new(backend.clone());
    config.upload_info=UploadInfoProvider::Static(serde_json::from_value(json!({"rails":[{"rail":"blossom","enabled":true},{"rail":"nip96","enabled":true}],"maxBytes":20})).unwrap());
    let mut seq = 0;
    config.generate_id = Box::new(move || {
        seq += 1;
        format!("upload-{seq}")
    });
    config.now = Box::new(|| NOW * 1000);
    let mut service = create_upload_service(config);
    for case in reference["upload"].as_array().unwrap() {
        let mut replies = vec![];
        service.handle_message("sample", &case["request"], &mut |msg| replies.push(msg));
        assert_eq!(json!(replies), case["replies"]);
        if case["request"]["request"]["rail"] == "blossom" {
            assert!(warnings.lock().unwrap().is_empty());
        }
    }
    assert_eq!(json!(*events.lock().unwrap()), reference["signed"]);
    backend.upload(&file("nip96"), &mut ctx()).unwrap();
    let log = warnings.lock().unwrap();
    assert_eq!(log.len(), 1);
    for marker in [
        "FW-UPLOAD-NIP96-HEX-001",
        "Nip96PayloadEncoding::Base64",
        "once per HTTP uploader",
    ] {
        assert!(log[0].contains(marker));
    }
}

#[test]
fn canonical_nip96_multipart_and_host_plan_have_one_destination() {
    let options = config(|request| {
        assert_eq!(request.url, NIP);
        let event = read_event(&request);
        assert_eq!(
            event["tags"][2],
            json!(["payload", STANDARD.encode(hex::decode(HASH).unwrap())])
        );
        let media = &request.headers["Content-Type"];
        let boundary = media
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        let text = String::from_utf8_lossy(&request.body);
        for fragment in [
            "filename=\"quote%22%5C%0D%0Afile\"",
            "Content-Type: image/png\r\n\r\n",
            "name=\"caption\"\r\n\r\nalt text",
            "name=\"content_type\"\r\n\r\nimage/png",
            "name=\"no_transform\"\r\n\r\ntrue",
        ] {
            assert!(text.contains(fragment), "{fragment}");
        }
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
        Ok(HttpUploadResponse::new(request.url, 200, nip96()))
    });
    let mut backend =
        create_http_uploader(options).with_warning_sink(|_| panic!("canonical path warned"));
    let request = UploadRequest {
        rail: None,
        filename: Some("quote\"\\\r\nfile".into()),
        mime_type: Some("image/png".into()),
        no_transform: Some(true),
        caption: Some("alt text".into()),
        metadata: Some(
            serde_json::from_value(json!({"server":"https://untrusted.example"})).unwrap(),
        ),
        ..file("nip96")
    };
    let plan = backend.plan_upload(&request, &ctx()).unwrap().unwrap();
    assert_eq!(plan.destination, NIP);
    assert_eq!(plan.rail, "nip96");
    assert!((plan.execute)(&request, &mut ctx()).unwrap().ok);
}

#[test]
fn server_selection_and_public_failures_are_explicit() {
    let mut options = config(|request| {
        assert_eq!(request.headers["Content-Type"], "image/jpeg");
        Ok(HttpUploadResponse::new(request.url, 201, blossom()))
    });
    options.rails.nip96 = None;
    let mut backend = create_http_uploader(options);
    let mut request = file("nip96");
    assert_eq!(
        backend
            .upload(&request, &mut ctx())
            .unwrap()
            .error
            .as_deref(),
        Some("no server configured")
    );
    request.rail = None;
    request.mime_type = Some("image/jpeg".into());
    let stored = backend.upload(&request, &mut ctx()).unwrap();
    assert_eq!(stored.rail, "blossom");
    assert_eq!(stored.mime_type, request.mime_type);
    for (server, error) in [
        ("", "unsupported rail"),
        ("file:///private", "invalid upload server"),
        ("https://example.com/?path=bad", "invalid upload server"),
    ] {
        let mut options = config(|_| panic!("must never fetch"));
        options.rails = if server.is_empty() {
            HttpUploaderRails::default()
        } else {
            HttpUploaderRails {
                nip96: None,
                blossom: Some(RailServerConfig {
                    servers: vec![server.into()],
                }),
            }
        };
        let mut backend = create_http_uploader(options);
        assert_eq!(
            backend
                .upload(&request, &mut ctx())
                .unwrap()
                .error
                .as_deref(),
            Some(error)
        );
    }
    let mut options = config(|_| panic!("must never fetch"));
    options.default_rail = Some("custom".into());
    let mut backend = create_http_uploader(options);
    assert_eq!(backend.upload(&request, &mut ctx()).unwrap().rail, "custom");
    let mut request = file("blossom");
    request.mime_type = Some("text/plain\r\nbad".into());
    assert_eq!(
        backend
            .upload(&request, &mut ctx())
            .unwrap()
            .error
            .as_deref(),
        Some("unsupported media type")
    );
}

fn try_response(
    request: &UploadRequest,
    url: &'static str,
    status: u16,
    body: Value,
) -> UploadResult {
    let options = config(move |_| Ok(HttpUploadResponse::new(url, status, body.clone())));
    create_http_uploader(options)
        .upload(request, &mut ctx())
        .unwrap()
}

#[test]
fn rejects_redirects_unconfirmed_storage_and_dishonest_descriptors() {
    for (url, status, body, error) in [
        (BLOB, 302, blossom(), "unapproved upload redirect"),
        (
            "https://blob.example/elsewhere",
            200,
            blossom(),
            "unapproved upload redirect",
        ),
        (BLOB, 413, Value::Null, "server rejected (HTTP 413)"),
        (BLOB, 202, blossom(), "server did not confirm storage"),
        (BLOB, 201, json!({}), "server returned no url"),
        (
            BLOB,
            201,
            json!({"url":"javascript:alert(1)"}),
            "server returned invalid url",
        ),
        (BLOB, 201, json!({"url":BLOB}), "server returned no sha256"),
        (
            BLOB,
            201,
            json!({"url":BLOB,"sha256":"0".repeat(64)}),
            "server returned mismatched sha256",
        ),
        (
            BLOB,
            201,
            json!({"url":BLOB,"sha256":HASH,"size":-1}),
            "server returned invalid size",
        ),
        (
            BLOB,
            201,
            json!({"url":BLOB,"sha256":HASH,"size":5}),
            "server returned mismatched size",
        ),
    ] {
        let result = try_response(&file("blossom"), url, status, body);
        assert_eq!(result.status, UploadState::Failed);
        assert_eq!(result.error.as_deref(), Some(error));
        assert_eq!(result.sha256.as_deref(), Some(HASH));
        assert!(result.url.is_none());
    }
}

#[test]
fn nip96_distinguishes_stored_hash_from_original_and_never_guesses_integrity() {
    let request = file("nip96");
    let stored = "0".repeat(64);
    let response = |tags: Value| json!({"status":"success","nip94_event":{"tags":tags}});
    for (body, error) in [
        (
            json!({"status":"error","message":"quota exceeded"}),
            "quota exceeded",
        ),
        (
            json!({"status":"processing"}),
            "server did not confirm storage",
        ),
        (
            response(json!([["url", NIP], ["url", BLOB]])),
            "server returned conflicting tags",
        ),
        (
            response(json!([["url", NIP], ["ox", stored]])),
            "server returned mismatched original sha256",
        ),
        (
            response(json!([["url", NIP], ["ox", HASH]])),
            "server returned no sha256",
        ),
        (
            response(json!([
                ["url", NIP],
                ["ox", HASH],
                ["x", HASH],
                ["size", "1"]
            ])),
            "server returned mismatched size",
        ),
        (
            response(json!([["url", NIP], ["fallback", "file:///secret"]])),
            "server returned invalid url",
        ),
        (response(json!({"url":NIP})), "server returned invalid tags"),
    ] {
        assert_eq!(
            try_response(&request, NIP, 201, body).error.as_deref(),
            Some(error)
        );
    }
    let body = response(json!([
        ["url", NIP],
        ["ox", HASH],
        ["x", stored],
        ["dim", "2x-2"]
    ]));
    let result = try_response(&request, NIP, 200, body.clone());
    assert_eq!(result.status, UploadState::Complete);
    assert_eq!(result.sha256, Some(stored));
    assert_eq!(result.original_sha256.as_deref(), Some(HASH));
    assert_eq!(result.dimensions, None);
    assert_eq!(result.size, None);
    let preserve = UploadRequest {
        no_transform: Some(true),
        ..request
    };
    assert_eq!(
        try_response(&preserve, NIP, 201, body).error.as_deref(),
        Some("server returned mismatched sha256")
    );
}

#[test]
fn changed_or_invalid_signatures_cannot_authorize_network_access() {
    for (scenario, expected) in [
        ("key", "upload signing identity changed"),
        ("content", "upload authorization changed"),
        ("signature", "invalid upload authorization"),
        ("decline", "upload authorization failed"),
    ] {
        let mut options = config(|_| panic!("untrusted event sent to server"));
        if scenario == "key" {
            options.signing_pubkey = Some("0".repeat(64));
        } else {
            let original = options.sign_event;
            options.sign_event = Arc::new(move |template| {
                let mut event = original(template)?;
                match scenario {
                    "content" => event["content"] = json!("changed"),
                    "signature" => event["sig"] = json!("0".repeat(128)),
                    _ => return Err("private signer information".into()),
                }
                Ok(event)
            });
        }
        let result = create_http_uploader(options)
            .upload(&file("nip96"), &mut ctx())
            .unwrap();
        assert_eq!(result.error.as_deref(), Some(expected));
    }
}

#[test]
fn cancellation_prevents_signing_transfer_and_late_success() {
    let mut options = config(|_| panic!("upload aborted before transfer"));
    options.nip96_payload = Nip96PayloadEncoding::Omit;
    let mut context = ctx();
    let signal = context.signal.clone();
    let signer = options.sign_event;
    options.sign_event = Arc::new(move |template| {
        assert_eq!(template["tags"].as_array().unwrap().len(), 2);
        signal.cancel();
        signer(template)
    });
    let mut uploader = create_http_uploader(options);
    let file = file("nip96");
    let cancelled = uploader.upload(&file, &mut context).unwrap();
    assert_eq!(cancelled.status, UploadState::Cancelled);
    assert_eq!(
        uploader
            .upload(&file, &mut context)
            .unwrap()
            .error
            .as_deref(),
        Some("user cancelled")
    );
    let mut clone = uploader.clone();
    let mut progress = UploaderContext::new("upload-2", "sample", move |_| {
        let duplicate = clone
            .clone()
            .upload(
                &UploadRequest::default(),
                &mut UploaderContext::new("upload-2", "sample", |_| {}),
            )
            .unwrap();
        assert_eq!(duplicate.error.as_deref(), Some("upload id unavailable"));
        clone.clone().cancel("upload-2");
    });
    assert_eq!(
        uploader.upload(&file, &mut progress).unwrap().status,
        UploadState::Cancelled
    );
    clone = create_http_uploader(config(|request| {
        request.signal.cancel();
        Ok(HttpUploadResponse::new(request.url, 201, nip96()))
    }));
    assert_eq!(
        clone.upload(&file, &mut ctx()).unwrap().status,
        UploadState::Cancelled
    );
}

#[test]
fn host_worker_runs_after_dispatch_and_queued_cancellation_prevents_signing() {
    let (schedule, tasks) = std::sync::mpsc::channel::<HttpUploadTask>();
    let (signed, templates) = std::sync::mpsc::channel();
    let mut options = config(|request| {
        assert_eq!(request.url, BLOB);
        assert_eq!(request.body, FILE);
        Ok(HttpUploadResponse::new(request.url, 201, blossom()))
    });
    let signer = options.sign_event;
    options.sign_event = Arc::new(move |event| {
        signed.send(event.clone()).unwrap();
        signer(event)
    });
    options.executor = Some(Arc::new(move |task| {
        schedule.send(task).map_err(|_| "closed".into())
    }));
    let backend = create_http_uploader(options);
    let mut service = create_upload_service(UploadServiceOptions::new(backend.clone()));
    let mut replies = vec![];
    let input = json!({"type":"upload.upload","id":"u","request":file("blossom")});
    service.handle_message("w", &input, &mut |v| replies.push(v));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["result"]["status"], "uploading");
    assert!(templates.try_recv().is_err());
    let task = tasks.try_recv().unwrap();
    std::thread::spawn(task).join().unwrap();
    assert_eq!(templates.try_recv().unwrap()["kind"], 24242);
    service.drain_messages(&mut |window, v| {
        assert_eq!(window, "w");
        replies.push(v);
    });
    assert_eq!(replies[1]["status"]["status"], "uploading");
    assert_eq!(replies[2]["status"]["status"], "complete");
    assert_eq!(replies[2]["status"]["sha256"], HASH);
    assert_eq!(
        replies[2]["status"]["uploadId"],
        replies[0]["result"]["uploadId"]
    );
    service.handle_message("other", &input, &mut |v| replies.push(v));
    service.on_window_destroyed("other");
    tasks.try_recv().unwrap()();
    assert!(templates.try_recv().is_err());
    service.drain_messages(&mut |_, _| panic!("cancelled operation leaked"));
    let mut direct = backend;
    let mut ctx = ctx();
    direct.upload(&file("blossom"), &mut ctx).unwrap();
    direct.cancel(&ctx.upload_id);
    assert!(ctx.signal.aborted());
    tasks.try_recv().unwrap()();
    assert!(templates.try_recv().is_err());
}

#[test]
fn failed_worker_submission_returns_a_terminal_and_releases_the_identifier() {
    let mut options = config(|_| panic!("no HTTP on failed dispatch"));
    options.executor = Some(Arc::new(|_| Err("private host detail".into())));
    let mut uploader = create_http_uploader(options);
    for _ in 0..2 {
        let response = uploader.upload(&file("nip96"), &mut ctx()).unwrap();
        assert_eq!(response.status, UploadState::Failed);
        assert_eq!(
            response.error.as_deref(),
            Some("upload dispatch unavailable")
        );
        assert_eq!(response.upload_id, "upload-1");
    }
}
