//! Cross-language vectors and stateful behavior for the environment and core handlers.
use kehto_mocks::*;
use kehto_runtime::{ServiceHandler, StatePersistence};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
fn web_reference_scenarios() {
    let cases: Vec<Vec<Value>> = serde_json::from_str(include_str!("web/requests.json")).unwrap();
    for scenario in cases {
        let env = create_mock_nap_environment(MockOptions::default());
        for case in scenario {
            let input = &case["input"];
            let window = case["win"].as_str().unwrap();
            let domain = input["type"].as_str().unwrap().split('.').next().unwrap();
            let service = env.get(domain).unwrap();
            let replies = service.dispatch(window, input);
            assert_eq!(json!(replies), case["replies"], "request {input}");
        }
    }
}

#[test]
fn environment_selection_reset_and_shared_data() {
    let mut options = MockOptions::default()
        .with_domains(["relay", "theme", "count", "inc"])
        .with_seed(19)
        .with_override(
            "theme",
            json!({"initialTheme":"light","latencyMs":2,"seed":3}),
        );
    options.except.push("count".into());
    let mut env = create_mock_nap_environment(options);
    assert_eq!(env.domains, ["shell", "storage", "inc", "relay", "theme"]);
    assert_eq!(
        env.get("theme").unwrap().mock.state()["current"]["title"],
        "Mock Light"
    );
    let relay = env.get("relay").unwrap();
    let before = env.store.events().len();
    relay.inject(&json!({"kind":1}), "alice");
    assert_eq!(env.store.events().len(), before + 1);
    env.state_persistence.set("host:one", "é").unwrap();
    env.reset_all();
    assert!(env.state_persistence.keys("").unwrap().is_empty());
    assert_eq!(env.store.events().len(), before);
    let supplied = MockNostrStore::new(vec![], 0);
    let options = MockOptions {
        store: Some(supplied.clone()),
        ..MockOptions::default()
    };
    let owned = create_mock_nap_environment(options);
    owned.store.publish(&json!({"kind":1}), "a");
    owned.reset_all();
    assert_eq!(supplied.events().len(), 1);
}

#[test]
fn user_changes_and_count_controls() {
    let mut service = create_mock_identity_service(MockOptions::default().with_user("alice"));
    assert_eq!(service.descriptor().name, "identity");
    assert!(service.message_capabilities().is_empty());
    assert!(service.mock.runtime().is_none());
    let mut replies = vec![];
    service.handle_message(
        "w",
        &json!({"type":"identity.getPublicKey","id":"p"}),
        &mut |m| replies.push(m),
    );
    assert_eq!(replies[0]["pubkey"], mock_pubkey("alice"));
    service.sign_out();
    assert_eq!(
        service.mock.sent()[1].message,
        json!({"type":"identity.changed","pubkey":""})
    );
    assert_eq!(
        service.dispatch("w", &json!({"type":"identity.getZaps"}))[0]["zaps"],
        json!([])
    );
    service.on_window_destroyed("w");
    service.sign_in("bob");
    assert_eq!(service.mock.sent().len(), 3);
    assert!(service.set_theme("dark").is_none());
    assert!(parse_mock_profile("bad").is_none());
    assert!(parse_mock_profile("[]").is_none());
    let count = create_mock_count_service(
        MockOptions::default().with_override("count", json!({"maxFilters":1,"relays":[]})),
    );
    count.fail_next("failed", Some("network"));
    let query = json!({"type":"count.query","filters":[{},{}]});
    assert_eq!(count.dispatch("a", &query)[0]["reason"], "network");
    assert_eq!(count.dispatch("a", &query)[0]["error"], "too-expensive");
    assert!(
        count.dispatch("a", &json!({"type":"count.query","filters":[{}]}))[0]
            .get("relays")
            .is_none()
    );
    assert_eq!(validate_count_filter(&json!({"limit":1,"until":2})), None);
}

#[test]
fn host_push_and_deterministic_clock() {
    let mut theme = create_mock_theme_service(
        MockOptions::default().with_override("theme", json!({"initialTheme":null})),
    );
    assert_eq!(
        theme.dispatch("a", &json!({"type":"theme.get"}))[0]["error"],
        "no active theme"
    );
    assert!(theme.set_theme(json!({"colors":{}})).is_none());
    let changed = theme.set_theme("dark").unwrap();
    assert_eq!(theme.mock.sent()[1].message, changed);
    assert!(!push_to_window(&theme, "unknown", changed.clone()));
    assert!(push_to_window(&theme, "a", changed.clone()));
    push_through(&theme, "a", changed.clone(), &mut |m| {
        assert_eq!(m, changed)
    });
    theme.on_unregistered();
    assert!(!push_to_window(&theme, "a", changed));
    let mut delayed = create_mock_theme_service(MockOptions {
        latency_ms: 25,
        ..Default::default()
    });
    let get = json!({"type":"theme.get","id":"r"});
    assert!(delayed.dispatch("a", &get).is_empty());
    assert!(delayed.mock.advance_by(24).is_empty());
    assert_eq!(delayed.mock.advance_by(1)[0].message["id"], "r");
    delayed.dispatch("b", &get);
    delayed.on_window_destroyed("b");
    assert!(delayed.mock.advance_by(25).is_empty());
    delayed.dispatch("a", &get);
    delayed.mock.reset();
    assert!(delayed.mock.advance_by(25).is_empty());
    assert!(delayed.mock.sent().is_empty());
    assert!(
        delayed
            .dispatch("a", &json!({"type":"theme.get.result"}))
            .is_empty()
    );
    assert!(delayed.plan_relay_operation("a", &get).is_none());
}

#[test]
fn custom_handler_lifecycle() {
    fn ping(c: &mut MockRouteContext<'_>, state: &mut Value) {
        assert!(c.runtime().is_none());
        assert_eq!(c.latency_ms(), 2);
        if c.message["stop"] == true {
            assert!(c.cancel_pending("a"));
            return;
        }
        state["seen"] = json!(true);
        c.reply(json!({"ok":true}));
        c.after(2, json!({"type":"example.pong"}));
    }
    let definition = MockServiceDefinition {
        domain: "example".into(),
        version: "0.1.0".into(),
        initial_state: json!({"seen":false}),
        routes: BTreeMap::from([("example.ping".into(), ping as MockRoute)]),
        capabilities: BTreeMap::from([("example.ping".into(), Some("relay:read".into()))]),
        pushes: BTreeMap::from([("example.pong".into(), None)]),
        ..Default::default()
    };
    let mut custom = define_mock_service(
        definition,
        MockOptions {
            latency_ms: 2,
            ..Default::default()
        },
    );
    assert_eq!(
        custom.message_capabilities()["example.ping"].as_deref(),
        Some("relay:read")
    );
    assert_eq!(custom.push_capabilities()["example.pong"], None);
    for w in ["a", "b"] {
        custom.dispatch(w, &json!({"type":"example.ping","id":"a"}));
    }
    custom.dispatch("a", &json!({"type":"example.ping","stop":true}));
    let deliveries = custom.mock.advance_by(2);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].window_id, "b");
    custom.on_capability_revoked("b", None);
    assert_eq!(custom.mock.advance_by(2).len(), 1);
    assert_eq!(custom.mock.state()["seen"], true);
    custom.mock.reset();
    assert_eq!(custom.mock.state()["seen"], false);
}

#[test]
fn explicit_metadata_and_control_options_survive_selection() {
    let env = create_mock_nap_environment(
        MockOptions::default()
            .with_domains(["identity", "count", "theme", "relay"])
            .with_override("identity", json!({"badges":[{"name":"Reader"}],"zaps":[]}))
            .with_override("theme", json!({"seed":7})),
    );
    let identity = env.get("identity").unwrap();
    let badges = identity.dispatch("a", &json!({"type":"identity.getBadges"}));
    assert_eq!(badges[0]["badges"], json!([{"name":"Reader"}]));
    let profile = parse_mock_profile(r#"{"name":"Lee","website":4,"displayName":"Lee"}"#).unwrap();
    assert_eq!(profile, json!({"name":"Lee","displayName":"Lee"}));
    let count = env.get("count").unwrap();
    count.fail_next("failed", None);
    let result = count.dispatch("a", &json!({"type":"count.query","filters":[{}],"id":"f"}));
    assert_eq!(result[0]["ok"], false);
    assert!(result[0].get("reason").is_none());
    let relay = env.get("relay").unwrap();
    relay.dispatch(
        "a",
        &json!({"type":"relay.subscribe","filters":[{"kinds":[42]}],"subId":"n"}),
    );
    assert!(relay.close_subscription("a", "n", None));
    assert_eq!(
        relay.mock.sent().last().unwrap().message,
        json!({"type":"relay.closed","subId":"n"})
    );
    let event = relay.inject(
        &json!({"kind":1,"content":"historic","created_at":1}),
        "alice",
    );
    assert_eq!(event["created_at"], 1);
    assert!(!is_allowed_mock_relay("wss://private.localhost./"));
}

#[test]
fn builtin_controls_do_not_mutate_custom_state() {
    let state = json!({"user":"custom","subscriptions":"private"});
    let custom = define_mock_service(
        MockServiceDefinition {
            domain: "relay".into(),
            version: "host".into(),
            initial_state: state.clone(),
            routes: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            pushes: BTreeMap::new(),
            ..Default::default()
        },
        MockOptions::default(),
    );
    custom.sign_out();
    custom.fail_next("failed", None);
    assert!(!custom.close_subscription("a", "sub", None));
    assert_eq!(custom.mock.state(), state);
}
