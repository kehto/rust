//! Wire examples and responses from kehto/web cce65053 createLinkService.
use kehto_runtime::ServiceHandler;
use kehto_services::{LegacyWarning, LinkOpenResult, LinkServiceOptions, create_link_service};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn request(service: &mut impl ServiceHandler, window: &str, message: Value) -> Vec<Value> {
    let mut replies = Vec::new();
    service.handle_message(window, &message, &mut |value| replies.push(value));
    replies
}

#[test]
fn web_link_results_and_legacy_warning_lifetime() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let output = log.clone();
    let mut service = create_link_service(LinkServiceOptions {
        allowed_protocols: vec!["https:".into(), "javascript:".into(), "nostr:".into()],
        open: Some(Box::new(|ctx| {
            assert_eq!(ctx.window_id, "win-link");
            assert!(!ctx.signal.aborted());
            if ctx.url.scheme() == "nostr" {
                assert_eq!(ctx.label, None);
                return LinkOpenResult::Denied;
            }
            assert_eq!(ctx.url.as_str(), "https://example.com/post/123");
            assert_eq!(ctx.label, Some("Open"));
            LinkOpenResult::Opened
        })),
        warning: LegacyWarning::new()
            .with_sink(move |value| output.lock().unwrap().push(value.to_string())),
    });
    let descriptor = service.descriptor();
    assert_eq!(
        (descriptor.name.as_str(), descriptor.version.as_str()),
        ("link", "1.0.0")
    );
    for (id, url, error) in [
        ("1", json!("./relative"), "invalid-url"),
        ("2", json!(false), "invalid-url"),
        ("3", json!("JaVaScRiPt:void(0)"), "unsupported-scheme"),
        ("4", json!("file:///etc/passwd"), "unsupported-scheme"),
        ("5", json!("http://example.com/"), "unsupported-scheme"),
    ] {
        let result = request(
            &mut service,
            "win-link",
            json!({"type":"link.open","id":id,"url":url}),
        );
        assert_eq!(
            result,
            [json!({"type":"link.open.result","id":id,"status":"denied","error":error})]
        );
    }
    assert!(log.lock().unwrap().is_empty());
    let open = json!({"type":"link.open","id":"link-1","url":"https://EXAMPLE.COM:443/post/123","options":{"label":"Open"}});
    let opened = json!({"type":"link.open.result","id":"link-1","status":"opened"});
    assert_eq!(
        request(&mut service, "win-link", open.clone()),
        std::slice::from_ref(&opened)
    );
    service.on_permission_revoked("win-link");
    assert!(request(&mut service, "win-link", open.clone()).is_empty());
    service.on_window_destroyed("win-link");
    assert_eq!(request(&mut service, "win-link", open), [opened]);
    assert_eq!(
        request(
            &mut service,
            "win-link",
            json!({"type":"link.open","id":"n","url":"nostr:npub1","options":{"label":123}})
        ),
        [json!({"type":"link.open.result","id":"n","status":"denied","error":"blocked-by-policy"})]
    );
    service.on_unregistered();
    let warnings = log.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    let warning = &warnings[0];
    assert!(warning.contains("[FW-LINK-LEGACY-001]"));
    assert!(warning.contains("RuntimeAdapter.permissions"));
    assert!(warning.contains("once per service instance"));
    assert!(!warning.contains("example.com"));
}

#[test]
fn malformed_ids_and_unrecognized_messages_never_trigger_navigation() {
    let mut service = create_link_service(Default::default());
    for id in [json!(false), json!(""), json!("💡".repeat(129))] {
        assert!(
            request(
                &mut service,
                "w",
                json!({"type":"link.open","id":id,"url":"https://example.com"})
            )
            .is_empty()
        );
    }
    assert!(
        request(
            &mut service,
            "w",
            json!({"type":"link.open.result","id":"id"})
        )
        .is_empty()
    );
    assert_eq!(
        request(
            &mut service,
            "w",
            json!({"type":"link.open","id":"id","url":"https://example.com"})
        ),
        [
            json!({"type":"link.open.result","id":"id","status":"denied","error":"blocked-by-policy"})
        ]
    );
}

#[test]
fn full_replay_set_fails_closed_and_another_window_is_unaffected() {
    let mut service = create_link_service(Default::default());
    for i in 0..4096 {
        let result = request(
            &mut service,
            "a",
            json!({"type":"link.open","id":i.to_string(),"url":"bad"}),
        );
        assert_eq!(result[0]["error"], "invalid-url");
    }
    let next = json!({"type":"link.open","id":"next","url":"bad"});
    assert_eq!(
        request(&mut service, "a", next.clone())[0]["error"],
        "blocked-by-policy"
    );
    assert_eq!(request(&mut service, "b", next)[0]["error"], "invalid-url");
}
