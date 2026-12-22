//! A live projection retains its interface until replacement. Losing the
//! provider mid-session must still settle its outstanding wire contract.
//! Sources and exact revisions are in fixtures/nap-directions.tsv.

use kehto_runtime::{Runtime, RuntimeAdapter, ServiceDescriptor, ServiceHandler, SessionEntry};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Link;
impl ServiceHandler for Link {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("link", "1")
    }

    fn handle_message(&mut self, _: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        send(json!({"type":"link.open.result","id":msg["id"],"status":"opened"}));
    }
}

#[test]
fn links_are_settled_when_the_host_withdraws_its_opener() {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let capture = warnings.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_warning: Some(Box::new(move |text| {
            capture.lock().unwrap().push(text.to_owned())
        })),
        ..Default::default()
    });
    runtime.register_service("link", Link);
    let source = SessionEntry::new("tab", "reader", "hash").with_domains(["link"]);
    let token = runtime.register_session(source);
    let req = json!({"type":"link.open","id":"l2","url":"https://example.test/"});
    let open = runtime.handle_bound_message(&token, &req);
    assert_eq!(open[0].message["status"], "opened");
    let hidden = json!({"type":"cvm.registry.has","id":"x"});
    assert!(runtime.handle_bound_message(&token, &hidden).is_empty());
    assert!(warnings.lock().unwrap().is_empty());

    runtime.unregister_service("link");
    for _ in 0..2 {
        let denied = runtime.handle_bound_message(&token, &req);
        assert_eq!(denied.len(), 1);
        assert_eq!(denied[0].token, token);
        assert_eq!(
            denied[0].message,
            json!({
                "type":"link.open.result","id":"l2","status":"denied","error":"blocked-by-policy"
            })
        );
    }
    let log = warnings.lock().unwrap();
    assert_eq!(log.len(), 1);
    assert!(log[0].contains("KEHTO_UNROUTED_SERVICE_DOMAIN"));
    assert!(log[0].contains("Register the link service"));
    assert!(!log[0].contains("example.test"));
}

#[test]
fn missing_providers_follow_their_own_result_and_cleanup_shapes() {
    let mut runtime = Runtime::default();
    let source = SessionEntry::new("tab", "reader", "hash").with_domains([
        "config", "cvm", "fs", "gamepad", "lists", "dm", "outbox", "upload", "resource", "ble",
        "serial", "webrtc", "common",
    ]);
    let token = runtime.register_session(source);
    for (kind, expected) in [
        (
            "config.registerSchema",
            json!({"ok":false,"code":"unsupported-draft"}),
        ),
        ("cvm.registry.has", json!({"has":false})),
        ("cvm.registry.list", json!({"error":"unsupported method"})),
        ("cvm.request", json!({"error":"unsupported method"})),
        ("fs.info", json!({"error":"unsupported"})),
        ("lists.supported", json!({"lists":[]})),
        (
            "lists.remove",
            json!({"ok":false,"error":"unsupported-list","supported":[]}),
        ),
        ("dm.conversations", json!({"error":"unavailable"})),
        (
            "outbox.query",
            json!({"events":[],"error":"relay list unavailable"}),
        ),
        (
            "upload.info",
            json!({"info":{"rails":[]},"error":"no server configured"}),
        ),
        ("ble.open", json!({"error":"unsupported"})),
        ("serial.open", json!({"error":"unsupported"})),
        ("webrtc.sendBytes", json!({"error":"unsupported"})),
        ("common.react", json!({"ok":false,"error":"unsupported"})),
    ] {
        let messages = runtime.handle_bound_message(&token, &json!({"type":kind,"id":"a1"}));
        assert_eq!(messages.len(), 1, "{kind}");
        let response = &messages[0].message;
        assert_eq!(response["type"], format!("{kind}.result"));
        assert_eq!(response["id"], "a1");
        for (field, value) in expected.as_object().unwrap() {
            assert_eq!(response[field], *value, "{kind}.{field}");
        }
    }
    for (kind, wire, field, value) in [
        ("config.get", "config.schemaError", "code", "no-schema"),
        (
            "config.subscribe",
            "config.schemaError",
            "code",
            "no-schema",
        ),
        (
            "gamepad.subscribe",
            "gamepad.state",
            "reason",
            "unavailable",
        ),
        ("outbox.subscribe", "outbox.closed", "subId", "sub1"),
        (
            "resource.bytes",
            "resource.bytes.error",
            "error",
            "blocked-by-policy",
        ),
    ] {
        let messages =
            runtime.handle_bound_message(&token, &json!({"type":kind,"id":"a1","subId":"sub1"}));
        assert_eq!(messages.len(), 1, "{kind}");
        assert_eq!(messages[0].message["type"], wire);
        assert_eq!(messages[0].message[field], value);
    }
    for kind in [
        "config.unsubscribe",
        "config.openSettings",
        "gamepad.unsubscribe",
        "resource.cancel",
        "outbox.close",
        "cvm.unknown",
    ] {
        assert!(
            runtime
                .handle_bound_message(&token, &json!({"type":kind,"id":"a1"}))
                .is_empty(),
            "{kind}"
        );
    }
}
