//! Replay file-domain wire and push vectors captured from kehto/web.

use kehto_mocks::{
    MockOptions, create_mock_nap_environment, decode_base64, encode_base64, extension_for_mime,
    mime_for_file_name, placeholder_bytes, sniff_mime,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Scenario {
    domain: String,
    options: Value,
    actions: Vec<Action>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    window_id: String,
    message: Value,
    sent: Value,
}

#[test]
fn web_upload_replies() {
    replay("upload");
}

fn replay(only: &str) {
    let scenarios: Vec<Scenario> = serde_json::from_str(include_str!("web/files.json")).unwrap();
    for Scenario {
        domain,
        options,
        actions,
    } in scenarios
    {
        if domain != only {
            continue;
        }
        let options = MockOptions::default()
            .with_domains([&domain])
            .with_override(&domain, options);
        let env = create_mock_nap_environment(options);
        let service = env
            .get(&domain)
            .unwrap_or_else(|| panic!("missing service {domain}"));
        let mut delivered = 0;
        for Action {
            window_id,
            message,
            sent,
        } in actions
        {
            service.dispatch(&window_id, &message);
            let log = service.mock.sent();
            assert_eq!(
                json!(&log[delivered..]),
                sent,
                "{domain} {window_id} {message}"
            );
            delivered = log.len();
        }
    }
}

#[test]
fn bytes_are_padded_and_mime_detection_matches_the_web_fixtures() {
    let bytes = placeholder_bytes("iso:debian-12-netinst", 16);
    assert_eq!(decode_base64(&encode_base64(&bytes)).unwrap(), bytes);
    assert_eq!(mime_for_file_name("EXAMPLE.JPEG"), "image/jpeg");
    assert_eq!(extension_for_mime("image/jpeg"), ".jpg");
    assert_eq!(extension_for_mime("unknown"), ".bin");
    for (bytes, mime) in [
        (b"\x89PNG".as_slice(), "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF8", "image/gif"),
        (b"%PDF", "application/pdf"),
        (b"<?xml version='1.0'?>", "image/svg+xml"),
        (b"<!-- head --><svg>", "image/svg+xml"),
        (b"", "application/octet-stream"),
    ] {
        assert_eq!(sniff_mime(bytes), mime);
    }
}

#[test]
fn web_fs_replies_and_ordered_watch_events() {
    replay("fs");
}

#[test]
fn web_resource_replies() {
    replay("resource");
}

#[test]
fn web_blossom_requests() {
    replay("blossom");
}
