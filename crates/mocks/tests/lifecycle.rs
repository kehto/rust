//! Lifetime, owner isolation, quotas, live delivery and mock host controls.
use kehto_mocks::*;
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use serde_json::{Value, json};

fn create(service: &MockService, source: &str) -> String {
    let request = json!({"type":"worker.create","id":"worker","source":source});
    service.dispatch("a", &request)[0]["workerId"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn worker_does_not_evaluate_untrusted_programs_and_orders_send_with_post() {
    let mut worker = create_mock_worker_service(MockOptions::default());
    let id = create(&worker, "deterministic fixture");
    assert_eq!(
        worker.dispatch(
            "b",
            &json!({"type":"worker.terminate","id":"x","workerId":id})
        )[0]["error"]["code"],
        "NOT_FOUND"
    );
    assert!(
        worker
            .dispatch("a", &json!({"type":"worker.info"}))
            .is_empty()
    );
    assert!(
        worker
            .dispatch(
                "a",
                &json!({"type":"worker.send","workerId":"never-allocated"})
            )
            .is_empty()
    );
    let result=worker.dispatch("a",&json!({"type":"worker.post","id":"one","workerId":id,"data":{"task":"sum","values":[5,8]}}));
    assert_eq!(result[0]["ok"], true);
    for data in [
        json!({"task":"sum","values":[0.5,2]}),
        json!({"task":"upper","text":"café"}),
        json!({"task":"reverse","items":[1,2]}),
        json!(false),
    ] {
        assert!(
            worker
                .dispatch(
                    "a",
                    &json!({"type":"worker.send","workerId":id,"data":data})
                )
                .is_empty()
        );
    }
    assert!(worker.mock.advance_by(4).is_empty());
    let messages = worker.mock.advance_by(1);
    let data = messages
        .iter()
        .map(|m| &m.message["data"])
        .collect::<Vec<_>>();
    assert_eq!(
        json!(data),
        json!([{"sum":13},{"sum":2.5},{"text":"CAFÉ"},{"items":[2,1]},{"echo":false}])
    );
    assert_eq!(worker.mock.state()["workers"][&id]["queued"], 0);
    assert!(worker.emit_message(&id, &json!("ready")));
    assert!(worker.crash(&id, "stopped"));
    assert!(!worker.emit_message(&id, &json!("late")));
    assert!(!worker.crash(&id, "stale"));
    let sent = worker.mock.sent();
    assert_eq!(sent[sent.len() - 2].message["type"], "worker.error");
    assert_eq!(sent.last().unwrap().message["reason"], "failed");
    worker.on_window_destroyed("a");
    assert_eq!(worker.mock.state()["workers"], json!({}));
}

#[test]
fn worker_limits_and_terminal_states_serialize_across_callbacks() {
    let options = MockOptions::default().with_override(
        "worker",
        json!({"tickMs":3,"limits":{
        "maxWorkers":1,"maxSourceBytes":8,"maxMessageBytes":8,"maxQueuedMessages":1}}),
    );
    let mut worker = create_mock_worker_service(options);
    let create_request = |options: Value, source: &str| json!({"type":"worker.create","id":"r","source":source,"options":options});
    for (options, source, code) in [
        (json!({"data":"opaque"}), "a", "NOT_ALLOWED"),
        (json!({"data":"unknown"}), "a", "INVALID_REQUEST"),
        (json!({}), "猫猫猫", "LIMIT_EXCEEDED"),
    ] {
        assert_eq!(
            worker.dispatch("a", &create_request(options, source))[0]["error"]["code"],
            code
        );
    }
    let id = create(&worker, "x");
    assert_eq!(
        worker.dispatch("a", &create_request(json!({}), "b"))[0]["error"]["code"],
        "LIMIT_EXCEEDED"
    );
    let post = json!({"type":"worker.post","id":"r","workerId":id,"data":null});
    assert_eq!(worker.dispatch("a", &post)[0]["ok"], true);
    assert_eq!(
        worker.dispatch("a", &post)[0]["error"]["code"],
        "LIMIT_EXCEEDED"
    );
    let due = worker.mock.advance_by(3);
    assert_eq!(due[0].message["type"], "worker.error");
    assert_eq!(due[1].message["reason"], "limitExceeded");
    for (source, reason) in [("throw", "failed"), ("close()", "selfClosed")] {
        create(&worker, source);
        assert_eq!(
            worker.mock.advance_by(3).last().unwrap().message["reason"],
            reason
        );
    }
    let id = create(&worker, "a");
    let bad = json!({"type":"worker.post","id":"post","workerId":id});
    assert_eq!(
        worker.dispatch("a", &bad)[0]["error"]["code"],
        "INVALID_REQUEST"
    );
    let overflow = json!({"type":"worker.send","workerId":id,"data":"猫猫猫"});
    let terminal = worker.dispatch("a", &overflow);
    assert_eq!(terminal[1]["reason"], "limitExceeded");
    let id = create(&worker, "a");
    let missing = json!({"type":"worker.send","workerId":id});
    assert_eq!(worker.dispatch("a", &missing)[1]["reason"], "failed");
    let id = create(&worker, "throw");
    worker.on_capability_revoked("a", Some("worker"));
    assert_eq!(
        worker.mock.sent().last().unwrap().message["reason"],
        "revoked"
    );
    assert_eq!(worker.mock.state()["workers"][&id]["state"], "closed");
    assert!(worker.mock.advance_by(3).is_empty());
}

#[test]
fn keys_preserve_cross_window_uniqueness_across_rebinds_and_teardown() {
    let mut keys = create_mock_keys_service(
        MockOptions::default().with_override("keys", json!({"reservedCombos":["Alt+B"]})),
    );
    let register = json!({"type":"keys.registerAction","id":"req","action":{"id":"do","label":"Do","defaultKey":"Option+F"}});
    assert_eq!(
        normalize_key_combo("  Command + CONTROL + shift + Option + x").unwrap(),
        "Alt+Ctrl+Shift+Meta+X"
    );
    assert_eq!(keys.dispatch("a", &register)[0]["binding"], "Alt+F");
    assert!(keys.dispatch("b", &register)[0].get("binding").is_none());
    assert!(keys.press_key("a", "Ctrl+").is_empty());
    assert_eq!(keys.press_key("a", "Alt+f"), ["do"]);
    assert!(keys.press_key("b", "Alt+f").is_empty());
    assert!(!keys.rebind("b", "do", Some("Option+B")));
    assert!(!keys.rebind("a", "do", Some("Shift")));
    assert!(!keys.rebind("a", "missing", None));
    assert!(keys.rebind("a", "do", None));
    assert!(keys.rebind("b", "do", Some("Alt+f")));
    assert_eq!(keys.press_key("b", "Alt+F"), ["do"]);
    keys.dispatch(
        "c",
        &json!({"type":"keys.unregisterAction","actionId":"do"}),
    );
    keys.dispatch("a", &json!({"type":"keys.forward"}));
    for n in 0..257 {
        keys.dispatch(
            "a",
            &json!({"type":"keys.forward","key":"f","code":n.to_string()}),
        );
    }
    let state = keys.mock.state();
    assert_eq!(state["forwarded"].as_array().unwrap().len(), 256);
    assert_eq!(state["forwarded"][0]["code"], "1");
    keys.on_permission_revoked("a");
    keys.on_window_destroyed("b");
    assert_eq!(keys.mock.state()["forwarded"], json!([]));
    let mut rtc = create_mock_webrtc_service(MockOptions::default());
    assert!(!rtc.rebind("b", "do", None));
    rtc.on_permission_revoked("a");
}

#[test]
fn relay_sends_local_plaintext_only_to_its_own_listeners() {
    let env = create_mock_nap_environment(MockOptions::default().with_domains(["relay", "outbox"]));
    let mut relay = env.get("relay").unwrap().clone();
    let mut outbox = env.get("outbox").unwrap().clone();
    let filters = json!([{"kinds":[42]}]);
    for (service, domain) in [(&relay, "relay"), (&outbox, "outbox")] {
        service.dispatch(
            "a",
            &json!({"type":format!("{domain}.subscribe"),"filters":filters,"subId":"sub"}),
        );
        service.dispatch(
            "b",
            &json!({"type":format!("{domain}.subscribe"),"filters":filters,"subId":"sub"}),
        );
    }
    let event = json!({"kind":42,"content":"shared fixture"});
    let request = json!({"type":"relay.publishEncrypted","id":"pub","event":event,"recipient":mock_pubkey("bob")});
    let deliveries = relay.dispatch("a", &request);
    assert_eq!(deliveries[0]["type"], "relay.event");
    assert_eq!(
        deliveries[0]["result"]["event"]["content"],
        event["content"]
    );
    let encrypted = &deliveries[1]["event"];
    assert_eq!(
        env.store.get(encrypted["id"].as_str().unwrap()).as_ref(),
        Some(encrypted)
    );
    assert_ne!(encrypted["content"], event["content"]);
    assert_eq!(
        outbox.mock.sent().last().unwrap().message["result"]["event"],
        *encrypted
    );
    for (service, reason) in [
        (&mut relay, "denied: relay:read"),
        (&mut outbox, "policy denied"),
    ] {
        service.on_capability_revoked("a", Some("relay:read"));
        let terminal = service.mock.sent().last().unwrap().clone();
        assert_eq!(terminal.message["reason"], reason);
        assert_eq!(terminal.window_id, "a");
        assert!(!service.close_subscription("a", "sub", None));
        assert!(service.close_subscription("b", "sub", Some("test complete")));
        service.on_window_destroyed("a");
    }
    let before = relay.mock.sent().len();
    relay.inject(&event, "alice");
    assert_eq!(relay.mock.sent().len(), before);
}

#[test]
fn explicit_relay_scope_and_signing_remain_local() {
    for destination in [
        "not a url",
        "mailto:test",
        "https://example.org",
        "ws://user@domain.test",
        "ws://localhost",
        "ws://127.0.0.1",
        "wss://[::1]",
        "wss://[::ffff:127.0.0.1]",
        "ws://[fd00::1]",
        "ws://[fe80::a]",
        "ws://[::]",
    ] {
        assert!(!is_allowed_mock_relay(destination), "{destination}");
    }
    assert!(is_allowed_mock_relay("wss://[2001:4860:4860::8888]"));
    assert!(is_allowed_mock_relay("wss://192.0.2.1"));
    let mut relay = create_mock_relay_service(MockOptions::default().with_user(""));
    let subscribe = json!({"type":"relay.subscribe","filters":[{}],"relay":"wss://absent.test/","subId":"none"});
    let plan = relay
        .relay_planner()
        .unwrap()
        .plan_relay_operation("a", &subscribe)
        .unwrap();
    assert!(plan.local_only && plan.relay_urls.is_empty());
    assert!(
        relay
            .relay_planner()
            .unwrap()
            .plan_relay_operation("a", &json!({"type":"relay.close"}))
            .is_err()
    );
    assert_eq!(
        relay.dispatch("a", &subscribe),
        [json!({"type":"relay.eose","subId":"none"})]
    );
    relay.inject(&json!({"kind":1}), "alice");
    assert_eq!(relay.mock.sent().len(), 1);
    assert!(
        relay
            .dispatch("a", &json!({"type":"relay.subscribe","filters":[{}]}))
            .is_empty()
    );
    let publish = json!({"type":"relay.publish","event":{"kind":1}});
    assert_eq!(
        relay.dispatch("a", &publish)[0]["error"],
        "no signer configured"
    );
    let outbox = create_mock_outbox_service(
        MockOptions::default().with_override("outbox", json!({"user":""})),
    );
    let request = json!({"type":"outbox.publish","event":{"kind":1},"options":{"toOutbox":false}});
    assert_eq!(outbox.dispatch("a", &request)[0]["error"], "publish denied");
    outbox.sign_in("alice");
    assert_eq!(outbox.dispatch("a", &request)[0]["relays"], json!({}));
    let theme = create_mock_theme_service(MockOptions::default());
    theme.sign_out();
    assert!(theme.mock.state().get("user").is_none());
}

#[test]
fn runtime_rechecks_grants_for_pushes_and_fences_old_endpoints() {
    let options = MockOptions::default()
        .with_domains(["system", "identity", "theme", "worker"])
        .with_override("system", json!({"latencyMs":2}));
    let env = create_mock_nap_environment(options);
    let mut runtime = Runtime::default();
    env.register(&mut runtime);
    let granted = || SessionEntry::new("tab", "app", "artifact").with_domains(env.domains.clone());
    let tab = runtime.register_session(granted());
    runtime.register_session(
        SessionEntry::new("excluded", "app", "artifact").with_domains(["storage"]),
    );
    let theme = env.get("theme").unwrap();
    let changed = theme.set_theme("light").unwrap();
    let live = runtime.drain_deliveries();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].window_id, "tab");
    assert_eq!(live[0].message, changed);
    let info = env.get("system").unwrap();
    let query = json!({"type":"system.scope","id":"r","name":"runtime"});
    assert!(runtime.handle_bound_message(&tab, &query).is_empty());
    info.mock.advance_by(2);
    assert_eq!(runtime.drain_deliveries()[0].message["id"], "r");
    runtime.handle_bound_message(&tab, &query);
    let new_tab = runtime.register_session(granted());
    assert!(info.mock.advance_by(2).is_empty());
    assert!(runtime.drain_deliveries().is_empty());
    let worker = env.get("worker").unwrap();
    let result = runtime.handle_bound_message(
        &new_tab,
        &json!({"type":"worker.create","id":"c","source":"echo"}),
    );
    let id = &result[0].message["workerId"];
    assert!(id.is_string());
    runtime.handle_bound_message(
        &new_tab,
        &json!({"type":"worker.send","workerId":id,"data":"ok"}),
    );
    worker.mock.advance_by(5);
    assert_eq!(runtime.drain_deliveries()[0].message["data"]["echo"], "ok");
    runtime.unregister_service("worker");
    assert!(!worker.emit_message(id.as_str().unwrap(), &json!("late")));
    assert!(worker.mock.runtime().is_none());
}

#[test]
fn shortcuts_without_default_keys_can_be_bound_later() {
    let keys = create_mock_keys_service(MockOptions::default());
    let register =
        json!({"type":"keys.registerAction","id":"register","action":{"id":"add","label":"Add"}});
    let result = keys.dispatch("panel", &register);
    assert_eq!(result[0].get("binding"), None);
    assert!(keys.rebind("panel", "add", Some("Ctrl+E")));
    assert_eq!(keys.press_key("panel", "CTRL+e"), ["add"]);
}

#[test]
fn aggregate_factories_keep_independent_state_until_a_store_is_shared() {
    let options = MockOptions::default().with_domains(["relay", "count"]);
    let services = create_mock_nap_services(&MOCK_NAP_REGISTRY, options.clone());
    assert_eq!(services.domains, ["count", "relay"]);
    let before = services.get("count").unwrap();
    let relay = services.get("relay").unwrap();
    let query = json!({"type":"count.query","id":"q","filters":[{"kinds":[42]}]});
    let event = json!({"kind":42,"content":"isolated example"});
    let count = before.dispatch("a", &query)[0]["count"].clone();
    relay.inject(&event, "alice");
    assert_eq!(before.dispatch("a", &query)[0]["count"], count);
    let mut runtime = Runtime::default();
    services.register(&mut runtime);
    assert!(runtime.has_service("relay"));
    services.reset_all();
    assert!(before.mock.sent().is_empty());

    let options = options
        .with_user("alice")
        .with_override("relay", json!({"user":"bob"}));
    let env = create_mock_nap_environment(options);
    assert_eq!(
        env.get("relay").unwrap().mock.state()["user"],
        mock_pubkey("alice")
    );
    env.get("relay").unwrap().inject(&event, "alice");
    assert_eq!(
        env.get("count").unwrap().dispatch("a", &query)[0]["count"],
        count.as_u64().unwrap() + 1
    );
}

#[test]
fn custom_routes_can_use_scalar_state_without_builtin_side_effects() {
    use std::collections::BTreeMap;
    fn next(c: &mut MockRouteContext<'_>, state: &mut Value) {
        *state = json!(state.as_u64().unwrap() + 1);
        c.reply(json!({"seq":state}));
    }
    let def = MockServiceDefinition {
        domain: "keys".into(),
        version: "example".into(),
        initial_state: json!(0),
        routes: BTreeMap::from([("keys.next".into(), next as MockRoute)]),
        capabilities: BTreeMap::new(),
        pushes: BTreeMap::new(),
        ..Default::default()
    };
    let mut custom = define_mock_service(def, MockOptions::default());
    assert!(!custom.rebind("x", "y", None));
    assert_eq!(
        custom.dispatch("x", &json!({"type":"keys.next"}))[0]["seq"],
        1
    );
    custom.on_window_destroyed("x");
    assert_eq!(custom.mock.state(), 1);
    custom.mock.reset();
    assert_eq!(custom.mock.state(), 0);
}

#[test]
fn registry_exposes_all_exact_routes_and_rejects_noncanonical_entries() {
    let env = create_mock_nap_environment(Default::default());
    assert_eq!(env.services.len(), 38);
    assert_eq!(env.domains.len(), 41);
    for domain in &env.service_domains {
        let service = env.get(domain).unwrap();
        let expected = find_mock_domain(domain).unwrap();
        assert_eq!(service.descriptor().description, expected.description);
        assert_eq!(service.mock.routes(), expected.routes);
    }
    let mut extra = find_mock_domain("theme").unwrap().clone();
    extra.domain = "new-domain".into();
    let services = create_mock_nap_services(&[extra], Default::default());
    assert!(services.domains.is_empty());
}

#[test]
fn closing_one_window_retires_only_its_live_store_listeners() {
    let mut relay = create_mock_relay_service(MockOptions::default());
    let subscribe = json!({"type":"relay.subscribe", "subId":"news", "filters":[{"kinds":[42]}]});
    for owner in ["one", "two"] {
        relay.dispatch(owner, &subscribe);
    }
    relay.on_window_destroyed("one");
    let before = relay.mock.sent().len();
    relay.inject(&json!({"kind":42,"content":"update"}), "alice");
    let sent = relay.mock.sent();
    assert_eq!(sent.len(), before + 1);
    assert_eq!(sent[before].window_id, "two");
    assert_eq!(sent[before].message["result"]["event"]["content"], "update");
}

#[test]
fn capture_access_is_checked_again_when_delivering_a_retained_artifact() {
    let mut capture = create_mock_capture_service(MockOptions {
        latency_ms: 10,
        ..MockOptions::default().with_override("capture", json!({"info":{"retentionMs":100}}))
    });
    let start = json!({"type":"capture.start","id":"start","request":{"source":"microphone"}});
    capture.dispatch("a", &start);
    let id = &capture.mock.advance_by(10)[0].message["session"]["captureId"];
    capture.dispatch(
        "a",
        &json!({"type":"capture.stop","id":"stop","captureId":id}),
    );
    let completed = capture.mock.advance_by(10);
    assert_eq!(completed[0].message["artifact"]["captureId"], *id);
    let status = json!({"type":"capture.status","id":"status","captureId":id});
    capture.dispatch("a", &status);
    capture.on_capability_revoked("a", Some("motion:read"));
    assert_eq!(
        capture.mock.advance_by(10)[0].message["status"]["state"],
        "completed"
    );
    capture.on_window_destroyed("a");
    capture.dispatch("a", &status);
    assert_eq!(
        capture.mock.advance_by(10)[0].message["error"]["code"],
        "capture-not-found"
    );
    capture.dispatch("a", &start);
    let next = &capture.mock.advance_by(10)[0].message["session"]["captureId"];
    assert_ne!(id, next);
    capture.on_capability_revoked("a", Some("capture"));
    let event = capture.mock.sent().pop().unwrap().message;
    assert_eq!(
        event["event"],
        json!({"captureId":next,"state":"cancelled","reason":"revoked"})
    );
}

#[test]
fn worker_limits_are_positive_finite_and_never_grant_the_opaque_posture() {
    let defaults = create_mock_worker_service(MockOptions::default());
    let worker = create_mock_worker_service(MockOptions::default().with_override(
        "worker",
        json!({"limits": {"maxWorkers":0, "maxMessageBytes":-1, "opaque":1}}),
    ));
    assert_eq!(
        worker.mock.state()["limits"],
        defaults.mock.state()["limits"]
    );
}
