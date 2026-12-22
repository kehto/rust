//! Exercise the same custom handler through a live runtime attachment and a raw sink.
use kehto_mocks::*;
use kehto_runtime::{Runtime, ServiceHandler};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn probe(c: &mut MockRouteContext<'_>, _: &mut Value) {
    let data = c.rng.hex(8);
    c.send(json!({"type":"echo.raw","data":data}));
    c.fail_with("denied", json!({"ok":false}));
}

fn definition() -> MockServiceDefinition {
    MockServiceDefinition {
        domain: "echo".into(),
        version: "1.0.0".into(),
        description: Some("Echo a probe".into()),
        state_factory: Some(|rng, options| json!({"initial":rng.hex(8),"seed":options.seed})),
        on_registered: Some(|_, state| state["attached"] = json!(true)),
        on_unregistered: Some(|state| state["attached"] = json!(false)),
        on_window_destroyed: Some(|owner, state| state["closed"] = json!(owner)),
        on_capability_revoked: Some(|owner, cap, state| state["revoked"] = json!([owner, cap])),
        routes: BTreeMap::from([("echo.probe".into(), probe as MockRoute)]),
        ..Default::default()
    }
}

#[test]
fn web_custom_lifecycle_and_raw_callback() {
    let web: Value = serde_json::from_str(include_str!("web/custom.json")).unwrap();
    let mut service = define_mock_service(definition(), MockOptions::default().with_seed(11));
    let mut runtime = Runtime::default();
    let mut states = vec![service.mock.state()];
    assert_eq!(json!(service.descriptor()), web["descriptor"]);
    assert_eq!(service.message_capabilities()["echo.probe"], None);
    runtime.register_service("echo", service.clone());
    states.push(service.mock.state());
    let mut direct = vec![];
    service.handle_message("one", &json!({"type":"echo.probe","id":"r"}), &mut |m| {
        direct.push(m)
    });
    assert_eq!(json!(direct), web["direct"]);
    assert_eq!(json!(service.mock.sent()), web["sent"]);
    service.on_capability_revoked("one", Some("read"));
    states.push(service.mock.state());
    service.on_window_destroyed("one");
    states.push(service.mock.state());
    runtime.unregister_service("echo");
    states.push(service.mock.state());
    service.mock.reset();
    states.push(service.mock.state());
    assert_eq!(json!(states), web["states"]);
    assert!(service.mock.sent().is_empty());
    assert_eq!(
        json!(service.dispatch("one", &json!({"type":"echo.probe","id":"r"}))),
        web["direct"]
    );
}

#[test]
fn custom_builtins_publish_only_explicit_requirements_and_delay_only_recorded_messages() {
    let definition = MockServiceDefinition {
        domain: "link".into(),
        kind: MockDomainKind::Service,
        routes: BTreeMap::from([("link.open".into(), probe as MockRoute)]),
        capabilities: BTreeMap::from([("link.open".into(), Some("link:open".into()))]),
        ..definition()
    };
    let service = define_mock_service(
        definition,
        MockOptions {
            now_ms: 7,
            latency_ms: 25,
            ..Default::default()
        },
    );
    assert_eq!(
        service.message_capabilities()["link.open"],
        Some("link:open".into())
    );
    let direct = service.dispatch("one", &json!({"type":"link.open","id":"x"}));
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0]["type"], "echo.raw");
    assert!(service.mock.sent().is_empty());
    assert_eq!(service.mock.now(), 7);
    assert!(service.mock.advance_by(24).is_empty());
    let due = service.mock.advance_by(1);
    assert_eq!(
        due[0].message,
        json!({"type":"link.open.result","id":"x","ok":false,"error":"denied"})
    );
    assert_eq!(service.mock.now(), 32);
    service.mock.reset();
    assert_eq!(service.mock.now(), 7);
}

#[test]
fn dispatch_count_is_independent_of_routes_and_delivery_count() {
    let service = define_mock_service(
        definition(),
        MockOptions {
            latency_ms: 5,
            ..Default::default()
        },
    );
    let observer = service.clone();
    assert_eq!(observer.mock.calls(), 0);
    assert!(
        service
            .dispatch("one", &json!({"type":"echo.absent"}))
            .is_empty()
    );
    assert_eq!(observer.mock.calls(), 1);
    let request = json!({"type":"echo.probe","id":"r"});
    assert_eq!(service.dispatch("two", &request).len(), 1);
    assert_eq!(observer.mock.calls(), 2);
    assert_eq!(observer.mock.advance_by(5).len(), 1);
    assert_eq!(observer.mock.calls(), 2);
    observer.mock.reset();
    assert_eq!(service.mock.calls(), 0);
}

#[test]
fn silent_keys_forward_distinguishes_an_accepted_dispatch_from_an_acl_denial() {
    // NAP-KEYS PR 9 (f3292a1) makes keys.forward one-way. The web isolation
    // scenario observes the change in backend.calls, independently of replies.
    let env = create_mock_nap_environment(MockOptions::default().with_domains(["keys"]));
    let keys = env.get("keys").unwrap();
    let mut runtime = Runtime::default();
    env.register(&mut runtime);
    let session =
        kehto_runtime::SessionEntry::new("panel", "notes", "a".repeat(64)).with_domains(["keys"]);
    let identity = session.identity();
    let token = runtime.register_session(session);
    let forward = json!({
        "type":"keys.forward", "key":"j", "code":"KeyJ",
        "ctrl":false, "alt":false, "shift":false, "meta":false
    });
    assert_eq!(keys.mock.calls(), 0);
    assert!(runtime.handle_bound_message(&token, &forward).is_empty());
    assert_eq!(keys.mock.calls(), 1);
    assert!(keys.mock.sent().is_empty());
    assert!(runtime.revoke(&identity, "keys:forward"));
    let before = keys.mock.calls();
    assert!(runtime.handle_bound_message(&token, &forward).is_empty());
    assert_eq!(keys.mock.calls(), before);
    assert_eq!(before, 1);
    env.reset_all();
    assert_eq!(keys.mock.calls(), 0);
}
