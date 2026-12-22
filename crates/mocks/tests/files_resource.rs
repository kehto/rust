//! Exercise resource classification, reference lookup and per-window cancellation.
use kehto_mocks::{
    MockOptions, MockService, create_mock_fs_service, create_mock_resource_service, linux_distros,
    mock_pubkey, parse_hashtree_ref,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn service(options: Value) -> MockService {
    create_mock_resource_service(MockOptions::default().with_override("resource", options))
}

fn error(s: &MockService, url: &str, code: &str) {
    assert_eq!(s.resolve(url).unwrap_err().error, code, "url={url}");
}

#[test]
fn rejects_private_hosts_before_consulting_even_seeded_resources() {
    let resource = service(json!({"resources":{"https://localhost/a":{"bytes":[1,2,3]}}}));
    for host in [
        "localhost",
        "a.localhost",
        "10.0.0.1",
        "127.0.0.1",
        "[::1]",
        "0.0.0.0",
        "172.16.0.1",
        "169.254.169.254",
        "[fd12::1]",
        "[fe80::100]",
        "[::ffff:7f00:1]",
        "user@example.net",
    ] {
        error(&resource, &format!("https://{host}/a"), "blocked-by-policy");
    }
    for host in ["[2606:4700:4700::1111]", "1.1.1.1"] {
        error(&resource, &format!("https://{host}/a"), "not-found");
    }
    error(&resource, "https:///", "invalid-request");
    error(&resource, "no-scheme", "invalid-request");
    error(&resource, "1://example.org", "invalid-request");
    error(&resource, "", "invalid-request");
    error(
        &create_mock_fs_service(Default::default()),
        "data:,abc",
        "invalid-request",
    );
    assert_eq!(resource.mock.state()["log"], json!([]));
}

#[test]
fn extras_and_data_are_classified_and_bounded_by_decoded_bytes() {
    let extra = service(json!({"resources":{
        "https://example.net/svg":{"bytes":b"<!--metadata--><svg/>".to_vec(),"mime":"text/plain"},
        "https://example.net/png":{"bytes":[137,80,78,71],"mime":"text/html"},
        "https://example.net/html":{"bytes":b"<script>".to_vec(),"mime":"text/html"},
        "https://example.net/bad":{"bytes":[1000]}
    }}));
    let image = extra.resolve("https://example.net/svg").unwrap();
    assert_eq!(image.mime, "image/png");
    assert!(image.bytes.starts_with(b"\x89PNG"));
    assert_eq!(
        extra.resolve("https://example.net/png").unwrap().mime,
        "image/png"
    );
    assert_eq!(
        extra.resolve("https://example.net/html").unwrap().mime,
        "application/octet-stream"
    );
    error(&extra, "https://example.net/bad", "decode-failed");
    let plain = extra.resolve("data:text/plain,foo%20%E2%98%83").unwrap();
    assert_eq!(plain.bytes, "foo ☃".as_bytes());
    assert_eq!(
        extra.resolve("data:application/json,%7B%7D").unwrap().mime,
        "application/json"
    );
    error(&extra, "data:text/plain", "invalid-request");
    for url in [
        "data:,bad%",
        "data:,%ff",
        "data:text/plain;base64,AB==",
        "data:text/plain;base64,AAE",
    ] {
        error(&extra, url, "decode-failed");
    }
    let capped = service(json!({"maxBytes":2}));
    error(&capped, "data:,abc", "too-large");
    error(
        &capped,
        linux_distros()[0]["mirrors"][0].as_str().unwrap(),
        "too-large",
    );
    let disabled = service(json!({"schemes":[{"scheme":"custom","enabled":true}]}));
    error(&disabled, "data:,a", "unsupported-scheme");
    error(&disabled, "nhash1foo", "unsupported-scheme");
    error(&disabled, "custom:abc", "unsupported-scheme");
}

#[test]
fn hashtree_is_scoped_to_the_public_fixture_and_requires_file_bytes() {
    let s = service(json!({}));
    let author = mock_pubkey("alice");
    let root = format!("htree://{author}/distros");
    let zero = "0".repeat(64);
    error(&s, &root, "invalid-request");
    error(&s, &format!("{root}/unknown"), "not-found");
    error(
        &s,
        &format!("{root}/SHA256SUMS#link-visible"),
        "invalid-request",
    );
    error(
        &s,
        &format!("{root}/SHA256SUMS#private"),
        "blocked-by-policy",
    );
    error(&s, &format!("{root}/SHA256SUMS#other"), "invalid-request");
    error(&s, &format!("{root}/SHA256SUMS#k={zero}"), "decode-failed");
    error(&s, &format!("htree://{author}/other/file"), "not-found");
    error(&s, "htree://invalid/distros", "invalid-request");
    error(&s, "htree://missing", "invalid-request");
    error(&s, "nhash1zzz", "invalid-request");
    let unknown = parse_hashtree_ref(&zero).unwrap();
    error(&s, unknown["cid"]["nhash"].as_str().unwrap(), "not-found");
    let sha = linux_distros()[0]["sha256"].as_str().unwrap();
    let keyed = parse_hashtree_ref(&format!("{sha}:{zero}")).unwrap();
    error(&s, keyed["cid"]["nhash"].as_str().unwrap(), "decode-failed");
    error(&s, &format!("blossom:{zero}"), "not-found");
    error(&s, &format!("blossom:{sha}.x/y"), "invalid-request");
}

#[test]
fn invalid_nostr_references_return_typed_failures() {
    let s = service(json!({}));
    let reference = |prefix: &str, bytes: &[u8]| {
        let token =
            bech32::encode::<bech32::Bech32>(bech32::Hrp::parse(prefix).unwrap(), bytes).unwrap();
        format!("nostr:{token}")
    };
    error(&s, &reference("nevent", &[0, 2, 1, 2]), "invalid-request");
    error(&s, &reference("naddr", &[0, 2, 1, 2]), "not-found");
    error(&s, &reference("note", &[0; 32]), "not-found");
}

#[test]
fn bulk_caps_and_item_errors_do_not_create_partial_success_envelopes() {
    let s = service(json!({"maxUrls":1}));
    assert!(
        s.dispatch("a", &json!({"type":"resource.bytes","url":"data:,abc"}))
            .is_empty()
    );
    let mut request = json!({"type":"resource.bytesMany","id":"7","urls":["data:,a","data:,b"]});
    let reply = s.dispatch("a", &request);
    assert_eq!(
        reply[0],
        json!({"type":"resource.bytesMany.error","id":"7","error":"too-large","message":"bulk cap is 1 URLs"})
    );
    request["urls"] = json!([false]);
    assert_eq!(s.dispatch("a", &request)[0]["error"], "invalid-request");
    request["urls"] = json!(["bad"]);
    let reply = s.dispatch("a", &request);
    assert_eq!(reply[0]["items"][0]["error"], "invalid-request");
    assert!(reply[0]["items"][0].get("blob").is_none());
    assert_eq!(
        s.mock.state()["log"],
        json!([{"url":"bad","ok":false,"error":"invalid-request","windowId":"a"}])
    );
}

#[test]
fn cancellation_replacement_and_destroy_only_remove_the_owning_request() {
    let mut s = create_mock_resource_service(MockOptions {
        latency_ms: 5,
        ..Default::default()
    });
    let mut request = json!({"type":"resource.bytes","id":"same","url":"data:,a"});
    for window in ["a", "b", "c"] {
        assert!(s.dispatch(window, &request).is_empty());
    }
    request["url"] = json!("data:,b");
    s.dispatch("b", &request);
    s.dispatch("a", &json!({"type":"resource.cancel","id":"same"}));
    assert_eq!(s.mock.state()["inFlight"].as_object().unwrap().len(), 2);
    s.on_window_destroyed("c");
    assert!(s.mock.advance_by(4).is_empty());
    let due = s.mock.advance_by(1);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].window_id, "b");
    assert_eq!(due[0].message["blob"], "Yg==");
    assert_eq!(s.mock.state()["inFlight"], json!({}));
    s.dispatch("b", &request);
    s.on_capability_revoked("b", Some("resource:read"));
    assert!(s.mock.advance_by(5).is_empty());
    s.dispatch("b", &json!({"type":"resource.info","id":"x"}));
    assert_eq!(
        s.mock.advance_by(5)[0].message["type"],
        "resource.info.result"
    );
    s.dispatch("b", &request);
    s.mock.reset();
    assert!(s.mock.advance_by(5).is_empty());
    assert_eq!(s.mock.state(), json!({"log":[],"inFlight":{}}));
}
