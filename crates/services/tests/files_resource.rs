//! NAP-RESOURCE PR 80 at ae5b9c6. No test opens an actual network connection.
use kehto_runtime::{ApprovalSignal, ServiceHandler};
use kehto_services::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

const URL: &str = "https://example.com/image.png";

fn fetch(service: &mut ResourceService, window: &str, msg: &Value) -> Vec<Value> {
    let mut replies = Vec::new();
    service.handle_message(window, msg, &mut |v| replies.push(v));
    replies
}

fn bytes(id: &str, url: &str) -> Value {
    json!({"type":"resource.bytes","id":id,"url":url})
}

fn info(id: &str) -> Value {
    json!({"type":"resource.info","id":id})
}

fn drain(service: &mut ResourceService) -> Vec<(String, Value)> {
    let mut sent = Vec::new();
    service.drain_messages(&mut |window, reply| sent.push((window.into(), reply)));
    sent
}

#[test]
fn web_resource_vectors_and_legacy_warning() {
    let cases: Value = serde_json::from_str(include_str!("files-web.json")).unwrap();
    let mut options = ResourceServiceOptions::new(|url, init| {
        assert_eq!(init.window_id(), "sample");
        assert_eq!(init.method(), "GET");
        assert!(init.identity().is_none());
        if url == URL {
            return Ok(ResourceResponse::classified([0, 1, 2, 255], ""));
        }
        if url.ends_with("?large") {
            return Ok(ResourceResponse::classified(b"large", "text/plain"));
        }
        Err(ResourceServiceError::new(
            ResourceErrorCode::NotFound,
            "absent",
        ))
    });
    options.resource_info = ResourceInfoProvider::Static(ResourceInfo {
        schemes: vec![ResourceSchemeInfo {
            scheme: "https".into(),
            enabled: true,
        }],
        max_bytes: Some(4),
        max_urls: Some(3),
    });
    let log = Arc::new(Mutex::new(Vec::new()));
    let output = log.clone();
    let mut service = create_resource_service(options)
        .with_warning_sink(move |text| output.lock().unwrap().push(text.to_owned()));
    assert_eq!(service.descriptor().name, "resource");
    for case in cases["resource"].as_array().unwrap() {
        let replies = fetch(&mut service, "sample", &case["request"]);
        assert_eq!(json!(replies), case["replies"], "{}", case["request"]);
    }
    let warnings = log.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("FW-RESOURCE-LEGACY-001"));
    assert!(warnings[0].contains("RuntimeAdapter.permissions"));
    assert!(warnings[0].contains("once per service instance"));
}

#[test]
fn network_authorization_rechecks_every_destination_before_connecting() {
    let mut service = create_resource_service(ResourceServiceOptions::new(|url, init| {
        let ip: IpAddr = "1.1.1.1".parse().unwrap();
        init.authorize_network(url, &[ip])?;
        init.authorize_network("https://example.com/redirect", &[ip])?;
        for addr in [
            "127.0.0.1",
            "192.168.10.1",
            "10.0.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.1.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:192.168.1.1",
        ] {
            assert_eq!(
                init.authorize_network(url, &[ip, addr.parse().unwrap()]),
                Err(ResourceAuthorizationError::AddressBlocked)
            );
        }
        for destination in ["https://[::1]/", "https://127.0.0.1/", "https://8.8.8.8/"] {
            assert_eq!(
                init.authorize_network(destination, &[ip]),
                Err(ResourceAuthorizationError::AddressBlocked)
            );
        }
        init.authorize_network(
            "wss://[2606:4700:4700::1111]/",
            &["2606:4700:4700::1111".parse().unwrap()],
        )?;
        assert_eq!(
            init.authorize_network("https://x/", &[]),
            Err(ResourceAuthorizationError::AddressBlocked)
        );
        assert_eq!(
            init.authorize_network("https://user:pass@example.com/", &[ip]),
            Err(ResourceAuthorizationError::Credentials)
        );
        assert_eq!(
            init.authorize_network("file:///bad", &[ip]),
            Err(ResourceAuthorizationError::UnsupportedScheme)
        );
        assert_eq!(
            init.authorize_network("bad", &[ip]),
            Err(ResourceAuthorizationError::InvalidDestination)
        );
        init.signal().cancel();
        assert_eq!(
            init.authorize_network(url, &[ip]),
            Err(ResourceAuthorizationError::Denied)
        );
        Ok(ResourceResponse::classified("bytes", "text/plain"))
    }));
    assert_eq!(
        fetch(&mut service, "w", &bytes("a", URL))[0]["error"],
        "blocked-by-policy"
    );
    assert_eq!(
        fetch(&mut service, "w", &bytes("b", "https://user@example.com/"))[0]["error"],
        "blocked-by-policy"
    );
    assert_eq!(
        fetch(&mut service, "w", &bytes("c", "http://example.org/"))[0]["error"],
        "unsupported-scheme"
    );
}

#[test]
fn verifies_blossom_original_before_delivering_transformed_bytes() {
    let original = b"<svg></svg>";
    let hash = hex::encode(Sha256::digest(original));
    let mut service = create_resource_service(ResourceServiceOptions::new(move |url, _| {
        if url.ends_with(".svg") {
            return ResourceResponse::rasterized(original, b"\x89PNG\r\n\x1a\n".to_vec());
        }
        if url.ends_with(".webp") {
            return ResourceResponse::rasterized(original, b"RIFF....WEBP".to_vec());
        }
        Ok(ResourceResponse::classified(original, "text/plain"))
    }));
    assert!(ResourceResponse::rasterized(original, b"not pixels".to_vec()).is_err());
    let urls = [
        URL.into(),
        format!("blossom:{hash}.svg"),
        format!("blossom:{hash}.webp"),
        format!("blossom:{}.bin", "0".repeat(64)),
        format!("blossom:sha256:{hash}"),
        format!("blossom:{hash}."),
        format!("blossom:{hash}.png#x"),
    ];
    let r = fetch(
        &mut service,
        "w",
        &json!({"type":"resource.bytesMany","id":"a","urls":urls}),
    );
    let items = &r[0]["items"];
    assert_eq!(items[0]["error"], "decode-failed");
    assert_eq!(items[1]["mime"], "image/png");
    assert_eq!(items[2]["mime"], "image/webp");
    assert_eq!(items[3]["message"], "Blossom hash mismatch");
    for item in &items.as_array().unwrap()[4..] {
        assert_eq!(item["error"], "invalid-request");
    }
}

#[test]
fn bytes_are_atomic_and_info_is_advisory() {
    let mut opts = ResourceServiceOptions::new(|url, _| {
        if url.starts_with("nhash") {
            return Err(ResourceServiceError::new(
                ResourceErrorCode::InvalidRequest,
                "invalid nhash",
            ));
        }
        Ok(ResourceResponse::classified(
            b"hi",
            " text/PLAIN; charset=UTF-8",
        ))
    });
    opts.resource_info = ResourceInfoProvider::Dynamic(Arc::new(|ctx| {
        if ctx.window_id == "broken" {
            return Err(ResourceServiceError::new(
                ResourceErrorCode::NetworkError,
                "policy unavailable",
            ));
        }
        Ok(ResourceInfo::default())
    }));
    let mut service = create_resource_service(opts);
    assert_eq!(
        fetch(&mut service, "ok", &bytes("a", URL))[0]["mime"],
        "text/plain"
    );
    assert_eq!(
        fetch(&mut service, "broken", &info("a"))[0]["error"],
        "unavailable"
    );
    assert_eq!(
        fetch(&mut service, "broken", &bytes("b", URL))[0]["error"],
        "network-error"
    );
    assert_eq!(
        fetch(&mut service, "ok", &bytes("b", "nhash1foo"))[0]["message"],
        "invalid nhash"
    );
    assert!(
        fetch(
            &mut service,
            "ok",
            &json!({"type":"resource.cancel","requestId":"b"})
        )
        .is_empty()
    );
    assert!(fetch(&mut service, "ok", &bytes("", URL)).is_empty());
    for i in 0..1024 {
        assert_eq!(fetch(&mut service, "ok", &info(&i.to_string())).len(), 1);
    }
    assert_eq!(fetch(&mut service, "ok", &bytes("a", URL)).len(), 1);
}

fn deferred() -> (ResourceService, Arc<Mutex<Vec<ResourceTask>>>) {
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let queue = tasks.clone();
    let mut options =
        ResourceServiceOptions::new(|_, _| Ok(ResourceResponse::classified(b"test", "text/plain")));
    options.max_in_flight = 1;
    options.executor = Some(Box::new(move |task| queue.lock().unwrap().push(task)));
    (create_resource_service(options), tasks)
}

#[test]
fn queued_work_is_cancellable_capped_and_retired_by_exact_owner() {
    let (mut service, tasks) = deferred();
    let input = bytes("a", URL);
    for window in ["w:1", "w", "w:1"] {
        assert!(fetch(&mut service, window, &input).is_empty());
    }
    assert_eq!(tasks.lock().unwrap().len(), 2);
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        fetch(&mut service, "w:1", &info("b"))[0]["error"],
        "quota-exceeded"
    );
    fetch(
        &mut service,
        "w:1",
        &json!({"type":"resource.cancel","id":"a"}),
    );
    fetch(
        &mut service,
        "w",
        &json!({"type":"resource.cancel","requestId":"a"}),
    );
    for job in std::mem::take(&mut *tasks.lock().unwrap()) {
        job();
    }
    assert_eq!(
        drain(&mut service),
        vec![(
            "w".into(),
            json!({
                "type":"resource.bytes.result","id":"a","mime":"text/plain","blob":"dGVzdA=="
            })
        )]
    );
    service.on_window_destroyed("w");
    fetch(&mut service, "w", &input);
    service.on_window_destroyed("w");
    fetch(&mut service, "w", &input);
    tasks.lock().unwrap().clear();
    assert_eq!(drain(&mut service)[0].1["error"], "network-error");
    fetch(&mut service, "w", &info("c"));
    service.on_unregistered();
    tasks.lock().unwrap().pop().unwrap()();
    assert!(drain(&mut service).is_empty());
}

#[test]
fn revocation_emits_one_terminal_and_preserves_no_late_replies() {
    let (mut service, tasks) = deferred();
    fetch(
        &mut service,
        "bulk",
        &json!({"type":"resource.bytesMany","id":"a","urls":[URL]}),
    );
    fetch(&mut service, "info", &info("a"));
    service.on_capability_revoked("bulk", None);
    service.on_permission_revoked("bulk");
    service.on_permission_revoked("info");
    for job in std::mem::take(&mut *tasks.lock().unwrap()) {
        job();
    }
    assert_eq!(
        drain(&mut service),
        vec![(
            "bulk".into(),
            json!({
                "type":"resource.bytesMany.error","id":"a","error":"blocked-by-policy","message":"resource permission revoked"
            })
        )]
    );
    assert!(drain(&mut service).is_empty());
}

#[test]
fn cancellation_during_bulk_prevents_following_fetches() {
    let mut service = create_resource_service(ResourceServiceOptions::new(|url, init| {
        assert_eq!(url, URL);
        init.signal().cancel();
        Ok(ResourceResponse::classified("first", "text/plain"))
    }));
    let input =
        json!({"type":"resource.bytesMany","id":"bulk","urls":[URL,"https://ignored.test/"]});
    assert_eq!(
        fetch(&mut service, "x", &input)[0]["error"],
        "blocked-by-policy"
    );
}

#[test]
fn playback_uses_host_only_stream_and_shared_cancellation() {
    let mut options = ResourceServiceOptions::new(|_, _| unreachable!());
    let service = create_resource_service(ResourceServiceOptions::new(|_, _| unreachable!()));
    assert!(
        service
            .open_stream("x", URL, ApprovalSignal::default())
            .is_err()
    );
    options.stream = Some(Arc::new(|url, init| {
        if url.ends_with("?cancel") {
            init.signal().cancel();
        }
        Ok(ResourceStream::new(
            "audio/mpeg",
            std::io::Cursor::new(b"audio"),
            init.signal().clone(),
        ))
    }));
    let service = create_resource_service(options);
    let signal = ApprovalSignal::default();
    let mut stream = service.open_stream("x", URL, signal.clone()).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"audio");
    signal.cancel();
    assert!(stream.read_to_end(&mut bytes).is_err());
    assert!(service.open_stream("x", URL, signal).is_err());
    assert!(
        service
            .open_stream("x", &format!("{URL}?cancel"), ApprovalSignal::default())
            .is_err()
    );
}

#[test]
fn finite_playback_uses_the_same_limits_as_wire_fetches() {
    let mut options = ResourceServiceOptions::new(|url, _| {
        let data = if url == URL { "0123" } else { "01234" };
        Ok(ResourceResponse::classified(data, "audio/ogg"))
    });
    options.resource_info = ResourceInfoProvider::Static(ResourceInfo {
        max_bytes: Some(4),
        ..Default::default()
    });
    let service = create_resource_service(options);
    let mut sound = service
        .open_bytes("view", URL, ApprovalSignal::default())
        .unwrap();
    assert_eq!(sound.mime, "audio/ogg");
    let mut bytes = Vec::new();
    sound.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"0123");
    let error = service
        .open_bytes("view", &format!("{URL}?large"), ApprovalSignal::default())
        .err()
        .unwrap();
    assert_eq!(error.code, ResourceErrorCode::TooLarge);
}

#[test]
fn a_reader_that_is_cancelled_during_io_cannot_return_audio_bytes() {
    struct DuringRead(ApprovalSignal);
    impl Read for DuringRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(42);
            self.0.cancel();
            Ok(buf.len())
        }
    }
    let signal = ApprovalSignal::default();
    let mut stream = ResourceStream::new("audio/mpeg", DuringRead(signal.clone()), signal);
    let mut bytes = [0; 8];
    assert!(stream.read(&mut bytes).is_err());
    assert_eq!(bytes, [0; 8]);
}
