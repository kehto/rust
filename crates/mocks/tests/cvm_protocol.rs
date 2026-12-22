//! NAP-CVM PR 31 (28cf1bdb5c64) security and lifecycle cases beyond the web fixtures.
use kehto_mocks::{
    McpForm, MockOptions, MockService, classify_mcp_message, create_mock_cvm_service,
    create_mock_theme_service, find_mock_cvm_server, is_cvm_server_ref, mock_pubkey,
    read_mock_cvm_resource, run_mock_cvm_tool, try_create_mock_cvm_service, validate_cvm_options,
};
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use serde_json::{Value, json};

fn request(pubkey: &str, id: &str, message: Value) -> Value {
    json!({"type":"cvm.request","id":id,"server":{"pubkey":pubkey},"message":message})
}
fn ping(pubkey: &str, id: &str, mcp: Value) -> Value {
    request(
        pubkey,
        id,
        json!({"jsonrpc":"2.0","id":mcp,"method":"ping"}),
    )
}

fn delayed(latency_ms: u64) -> MockService {
    create_mock_cvm_service(MockOptions {
        latency_ms,
        ..Default::default()
    })
}

#[test]
fn validate_forms_and_host_policy_before_opening_a_session() {
    let echo = mock_pubkey("cvm:echo-vm");
    for invalid in [json!(0), json!(1.5), json!(300_001), json!(null)] {
        let options =
            MockOptions::default().with_override("cvm", json!({"serverRequestTimeoutMs":invalid}));
        assert!(try_create_mock_cvm_service(options.clone()).is_err());
        let service = create_mock_cvm_service(options);
        assert_eq!(
            service.dispatch("one", &ping(&echo, "p", json!(1)))[0]["error"],
            "invalid request"
        );
    }
    for invalid in [json!({"deniedServers":[null]}), json!({"maxTimeoutMs":-1})] {
        assert!(
            try_create_mock_cvm_service(MockOptions::default().with_override("cvm", invalid))
                .is_err()
        );
    }
    assert!(is_cvm_server_ref(
        &json!({"pubkey":echo,"relays":["wss://example.test/"]})
    ));
    assert!(!is_cvm_server_ref(&json!({"pubkey":echo.to_uppercase()})));
    for invalid in [
        json!({"id":true,"method":"ping"}),
        json!({"id":1.5,"method":"ping"}),
        json!({"id":1,"error":{}}),
        json!({"id":1,"error":{"code":-1,"message":1}}),
        json!({"id":1,"result":[]}),
        json!({"id":1,"result":{},"params":{}}),
        json!({"id":1,"method":"ping","error":{"code":-1,"message":"no"}}),
        json!({"method":""}),
        json!({"method":null}),
    ] {
        let mut message = invalid;
        message["jsonrpc"] = json!("2.0");
        assert_eq!(classify_mcp_message(&message), None, "{message}");
    }
    assert_eq!(
        classify_mcp_message(&json!({"jsonrpc":"2.0","method":"ping","id":-1})),
        Some(McpForm::Request)
    );
    assert_eq!(
        validate_cvm_options(Some(&json!({"timeoutMs":1.0})), 1),
        Ok(())
    );
    assert_eq!(
        validate_cvm_options(Some(&json!({"timeoutMs":1.1})), 5),
        Err("invalid timeout")
    );
    let service = create_mock_cvm_service(MockOptions::default());
    for message in [
        json!({"jsonrpc":"2.0","id":"srv-1","result":{}}),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled"}),
    ] {
        assert_eq!(
            service.dispatch("one", &request(&echo, "r", message))[0]["error"],
            "invalid message"
        );
    }
    assert_eq!(service.mock.state()["sessions"], json!({}));
    for (id, number) in [
        ("r", json!(-0.0)),
        ("s", json!(0)),
        ("t", json!(1.0)),
        ("u", json!(1)),
    ] {
        let result = service.dispatch("one", &ping(&echo, id, number));
        assert_eq!(result[0].get("error").is_some(), matches!(id, "s" | "u"));
    }
    assert!(
        service
            .dispatch("one", &json!({"type":"cvm.unrecognized"}))
            .is_empty()
    );
}

#[test]
fn registry_filters_pinned_providers_and_enforces_current_permission_on_every_call() {
    let echo = mock_pubkey("cvm:echo-vm");
    let policy = MockOptions::default().with_override("cvm", json!({"deniedServers":[echo]}));
    let service = create_mock_cvm_service(policy);
    for operation in ["has", "call", "describe"] {
        let mut request = json!({
            "type":format!("cvm.registry.{operation}"),"id":"select",
            "selector":{"family":"echo"},"tool":"echo",
            "options":{"server":{"pubkey":"short"}}
        });
        let result = service.dispatch("one", &request);
        assert_eq!(result[0]["error"], "invalid request");
        request["options"] = json!({"server":{"pubkey":echo}});
        let result = service.dispatch("one", &request);
        match operation {
            "has" => assert_eq!(result[0]["has"], false),
            "call" => assert_eq!(result[0]["error"], "policy denied"),
            _ => assert_eq!(result[0]["entry"]["family"], "echo"),
        }
    }
    let bad = json!({"type":"cvm.registry.call","id":"s","selector":{"family":"echo"},"tool":"echo","options":{"cache":"bad"}});
    assert_eq!(service.dispatch("one", &bad)[0]["error"], "invalid request");
    assert_eq!(service.mock.state()["sessions"], json!({}));
    assert!(find_mock_cvm_server("missing").is_none());
    let fake = json!({"tools":[{"name":"unimplemented"}],
        "resources":[{"uri":"mock://other"},{"uri":"mock://distros/missing"}]});
    assert!(run_mock_cvm_tool(&fake, "unimplemented", &json!({})).is_none());
    for uri in ["mock://other", "mock://distros/missing"] {
        assert!(read_mock_cvm_resource(&fake, uri).is_none());
    }
}

#[test]
fn privilege_and_window_boundaries_cover_notifications_requests_and_payment_controls() {
    let echo = mock_pubkey("cvm:echo-vm");
    let theme = create_mock_theme_service(MockOptions::default());
    assert!(!theme.emit_notification("one", &echo, "ping", None));
    assert!(
        theme
            .emit_server_request("one", &echo, "ping", None)
            .is_none()
    );
    let mut service = create_mock_cvm_service(MockOptions::default());
    service.dispatch("one", &ping(&echo, "r", json!(1)));
    for message in [
        json!({"jsonrpc":"2.0","method":"notifications/payment_required"}),
        json!({"jsonrpc":"2.0","id":"srv-1","error":{"code":-32042,"message":"pay"}}),
    ] {
        assert_eq!(
            service.dispatch("one", &request(&echo, "x", message))[0]["error"],
            "policy denied"
        );
    }
    assert!(!service.emit_notification("one", &echo, "notifications/payment_required", None));
    assert!(!service.emit_notification("one", &echo, "", None));
    assert!(
        service
            .emit_server_request("one", &echo, "ping", Some(json!([])))
            .is_none()
    );
    service.on_capability_revoked("one", Some("cvm:discover"));
    assert!(service.emit_notification("one", &echo, "ping", None));
    service.on_capability_revoked("one", None);
    assert!(!service.emit_notification("one", &echo, "ping", None));
}

#[test]
fn close_cancels_only_its_server_progress_and_completes_pending_calls_before_ack() {
    let echo = mock_pubkey("cvm:echo-vm");
    let distro = mock_pubkey("cvm:distro-vm");
    let service = delayed(30);
    let mut pending = ping(&echo, "first", json!(1));
    pending["message"]["params"] = json!({"_meta":{"progressToken":"one"}});
    service.dispatch("a", &pending);
    service.dispatch("b", &pending);
    service.dispatch("a", &ping(&distro, "other", json!(1)));
    service.dispatch("a",&json!({"type":"cvm.registry.call","id":"lookup","selector":{"family":"echo"},"tool":"echo"}));
    service.dispatch(
        "a",
        &json!({"type":"cvm.close","id":"close","server":{"pubkey":echo}}),
    );
    assert!(service.mock.advance_by(29).is_empty());
    let sent = service.mock.advance_by(1);
    let a: Vec<_> = sent
        .iter()
        .filter(|m| m.window_id == "a")
        .map(|m| &m.message)
        .collect();
    let b: Vec<_> = sent
        .iter()
        .filter(|m| m.window_id == "b")
        .map(|m| &m.message)
        .collect();
    assert_eq!(a.len(), 4);
    assert_eq!(a[0]["id"], "other");
    assert_eq!(a[0]["message"]["id"], 1);
    assert_eq!(
        *a[1],
        json!({"type":"cvm.request.result","id":"first","error":"session closed"})
    );
    assert_eq!(
        *a[2],
        json!({"type":"cvm.registry.call.result","id":"lookup","error":"session closed"})
    );
    assert_eq!(*a[3], json!({"type":"cvm.close.result","id":"close"}));
    assert_eq!(b.len(), 2);
    assert_eq!(b[0]["type"], "cvm.event");
    assert_eq!(b[1]["message"]["result"], json!({}));
    assert!(sent.iter().all(|m| m.message.get("_cvm").is_none()));
    assert!(service.mock.advance_by(30).is_empty());
}

#[test]
fn accepted_long_deadlines_survive_thirty_seconds_and_timeouts_complete_once() {
    let echo = mock_pubkey("cvm:echo-vm");
    let service = delayed(45_000);
    let mut long = ping(&echo, "long", json!(1));
    long["options"] = json!({"timeoutMs":120_000});
    service.dispatch("one", &long);
    let mut short = ping(&echo, "short", json!(2));
    short["message"]["params"] = json!({"_meta":{"progressToken":1}});
    service.dispatch("one", &short);
    let expired = service.mock.advance_by(30_000);
    assert_eq!(expired.len(), 1);
    assert_eq!(
        expired[0].message,
        json!({"type":"cvm.request.result","id":"short","error":"relay timeout"})
    );
    let done = service.mock.advance_by(15_000);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].message["id"], "long");
    assert_eq!(done[0].message["message"]["result"], json!({}));
    assert!(service.mock.advance_by(120_000).is_empty());
}

#[test]
fn runtime_replacement_releases_correlations_and_never_redirects_old_replies() {
    let echo = mock_pubkey("cvm:echo-vm");
    let mut runtime = Runtime::default();
    let service = delayed(10);
    runtime.register_service("cvm", service.clone());
    let session = || SessionEntry::new("one", "app", "hash").with_domains(["cvm"]);
    let owner = runtime.register_session(session());
    let message = ping(&echo, "p", json!(1));
    assert!(runtime.handle_bound_message(&owner, &message).is_empty());
    assert_eq!(
        service
            .emit_server_request("one", &echo, "ping", None)
            .as_deref(),
        Some("srv-1")
    );
    let deliveries = runtime.drain_deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].window_id, "one");
    assert_eq!(deliveries[0].message["type"], "cvm.event");
    let _next = runtime.register_session(session());
    assert!(!service.emit_notification("one", &echo, "ping", None));
    assert!(service.mock.advance_by(100).is_empty());
    assert!(runtime.drain_deliveries().is_empty());

    // A standalone call without a registered runtime endpoint can exercise
    // request handling but cannot turn an undeliverable push into a pending ID.
    service.dispatch("absent", &message);
    assert!(
        service
            .emit_server_request("absent", &echo, "ping", None)
            .is_none()
    );
    assert_eq!(
        service.mock.state()["sessions"][format!("absent:{echo}")]["outstandingServerRequests"],
        json!([])
    );
}

#[test]
fn discovery_deadline_and_allowed_payment_modes_are_independent_of_tool_result_cache() {
    let service = delayed(30_001);
    service.dispatch("one", &json!({"type":"cvm.discover","id":"discovery"}));
    assert!(service.mock.advance_by(29_999).is_empty());
    assert_eq!(
        service.mock.advance_by(1)[0].message,
        json!({"type":"cvm.discover.result","id":"discovery","error":"relay timeout"})
    );
    assert!(service.mock.advance_by(1).is_empty());
    for payment in ["deny", "prompt", "allow"] {
        assert_eq!(
            validate_cvm_options(Some(&json!({"payment":payment})), 300_000),
            Ok(())
        );
    }
    let service = create_mock_cvm_service(MockOptions::default());
    let unknown =
        json!({"type":"cvm.registry.has","id":"r","selector":{"schemaHash":"not-a-hash"}});
    assert_eq!(
        service.dispatch("one", &unknown)[0]["error"],
        "invalid request"
    );
}

#[test]
fn an_extended_route_registry_does_not_make_an_unknown_cvm_message_a_request() {
    // Environment builders can pass registry entries newer than a mock.
    // Unknown operations remain silent even when the entry advertises them.
    let mut entry = kehto_mocks::find_mock_domain("cvm").unwrap().clone();
    entry.routes.push("cvm.unknown".into());
    let environment = kehto_mocks::create_mock_nap_services(&[entry], MockOptions::default());
    let service = environment.get("cvm").unwrap();
    assert!(
        service
            .dispatch("one", &json!({"type":"cvm.unknown","id":"ignore"}))
            .is_empty()
    );
    assert!(service.mock.sent().is_empty());

    // A standalone caller omitting the envelope ID gets identical behavior
    // with an immediate and delayed fixture. Never synthesize a correlation.
    let discover = json!({"type":"cvm.discover"});
    let immediate = service.dispatch("one", &discover);
    assert!(immediate[0].get("id").is_none());
    let pending = delayed(1);
    pending.dispatch("one", &discover);
    assert_eq!(pending.mock.advance_by(1)[0].message, immediate[0]);
}
