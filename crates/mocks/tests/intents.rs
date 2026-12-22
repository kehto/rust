//! Replays the pinned @kehto/mocks service operations, including actual pushes.
//! Refresh with `node crates/mocks/scripts/intents.mjs /path/to/kehto/web`.

use kehto_mocks::{
    MOCK_NAPPLETS, MOCK_NAVIGATION_CONVENTIONS, MockOptions, MockService, canonical_json,
    create_mock_catalog_service, create_mock_intent_service, create_mock_navigation_service,
    mock_archetypes, mock_catalog_snapshot, mock_contracts_for, mock_intent_availability,
    mock_napplet_address, parse_mock_convention, resolve_mock_handler,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn string(value: &Value) -> &str {
    value.as_str().expect("text in Web capture")
}

fn run_step(service: &mut MockService, step: &Value) -> Option<Value> {
    let args = &step["args"];
    match string(&step["command"]) {
        "send" => {
            let replies = service.dispatch(string(&args[0]), &args[1]);
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0], step["sent"][0]["message"]);
        }
        "reset" => service.mock.reset(),
        "onWindowDestroyed" => service.on_window_destroyed(string(&args[0])),
        "bindWindow" => service.bind_window(string(&args[0]), string(&args[1])),
        "setDefault" => return service.set_default(string(&args[0]), args[1].as_str()),
        "back" => return service.back(string(&args[0])),
        "forward" => return service.forward(string(&args[0])),
        "revisit" => return service.revisit(string(&args[0]), string(&args[1])),
        "timeoutRevisit" => service.timeout_revisit(string(&args[0])),
        "view" => return service.view(string(&args[0])),
        "state" => {
            let state = service.mock.state();
            let mut selected = json!({});
            for key in args.as_array().unwrap().iter().map(string) {
                selected[key] = state[key].clone();
            }
            return Some(selected);
        }
        name => panic!("unknown Web operation {name}"),
    }
    None
}

#[test]
fn web_traces_match_controls_replies_delivery_and_lifecycle() {
    let traces: Value = serde_json::from_str(include_str!("web/intents.json")).unwrap();
    for case in traces.as_array().unwrap() {
        let domain = string(&case["domain"]);
        let options = MockOptions::default().with_override(domain, case["options"].clone());
        let mut service = match domain {
            "catalog" => create_mock_catalog_service(options),
            "intent" => create_mock_intent_service(options),
            "navigation" => create_mock_navigation_service(options),
            _ => panic!("unexpected domain {domain}"),
        };
        for step in case["steps"].as_array().unwrap() {
            let before = service.mock.sent().len();
            let result = run_step(&mut service, step);
            assert_eq!(result.as_ref(), step.get("returned"), "{domain}: {step}");
            let sent = service.mock.sent();
            let new = sent.get(before..).unwrap_or_default();
            assert_eq!(json!(new), step["sent"], "{domain}: {step}");
        }
    }
}

#[test]
fn discovery_uses_only_complete_advertisements_and_opaque_selectors() {
    assert_eq!(mock_archetypes(&MOCK_NAPPLETS), ["profile", "note", "feed"]);
    assert_eq!(mock_contracts_for(&MOCK_NAPPLETS[1], "feed").len(), 2);
    assert_eq!(mock_napplet_address(&MOCK_NAPPLETS[2]), None);
    assert_eq!(
        parse_mock_convention("napplet:r2/create-1"),
        Some(("r2", "create-1"))
    );
    for identity in [
        "",
        "napplet:profile",
        "napplet:/open",
        "napplet:-a/open",
        "napplet:a/open/more",
        "napplet:a/OPEN",
    ] {
        assert_eq!(parse_mock_convention(identity), None);
    }

    let mut profile = MOCK_NAPPLETS[0].clone();
    profile["roles"] = json!(["profile", "editor"]);
    profile["intents"] = json!([
        {"convention":"napplet:profile/open","params":["pubkey"],"extra":"ignore"},
        {"convention":"napplet:profile/open","params":["relays"]},
        {"convention":"napplet:profile/edit","params":[1]},
        {"convention":"napplet:profile/open?x=1","params":[]},
        {"convention":"napplet:other/open","params":[]}
    ]);
    let catalog = [profile.clone()];
    let available = mock_intent_availability(&catalog, "profile", &json!({}));
    assert_eq!(available["candidates"][0]["actions"], json!(["open"]));
    assert_eq!(
        available["candidates"][0]["contracts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        available["candidates"][0]["contracts"][0]
            .get("extra")
            .is_none()
    );
    assert_eq!(resolve_mock_handler(&catalog, "editor", &json!({})), None);
    let mut snapshot = profile.clone();
    snapshot["kind"] = json!(5129);
    snapshot["id"] = json!("pinned-snapshot");
    let mut forged = profile.clone();
    forged["id"] = json!("default");
    let mut incomplete = profile.clone();
    incomplete["id"] = json!("bad-id");
    incomplete["pubkey"] = json!("not a key");
    let mut invalid_kind = profile.clone();
    invalid_kind["id"] = json!("invalid-kind");
    invalid_kind["kind"] = json!(1);
    let snapshot = mock_catalog_snapshot(
        &[
            profile.clone(),
            profile,
            snapshot,
            forged,
            incomplete,
            invalid_kind,
        ],
        &json!({"profile":"pinned-snapshot"}),
    );
    assert_eq!(snapshot["napplets"].as_array().unwrap().len(), 2);
    assert!(snapshot["napplets"][1]["identity"].get("dTag").is_none());
    assert_eq!(
        snapshot["handlers"],
        json!([
            {"archetype":"profile","currentHandler":"pinned-snapshot"},
            {"archetype":"editor","currentHandler":null}
        ])
    );
}

#[test]
fn controls_are_scoped_and_reset_restores_overrides() {
    let options = MockOptions::default().with_override(
        "intent",
        json!({
            "defaults":{"profile":"catalog-profile-viewer"},
        }),
    );
    let service = create_mock_intent_service(options);
    assert!(service.view("A").is_none());
    assert!(service.back("A").is_none());
    service.timeout_revisit("A");
    assert!(service.mock.advance_by(30_000).is_empty());
    service.set_default("profile", None);
    service.mock.reset();
    assert_eq!(
        service.mock.state()["defaults"]["profile"],
        "catalog-profile-viewer"
    );

    let navigation = create_mock_navigation_service(MockOptions::default());
    navigation.bind_window("A", "not-an-intent-service");
    assert_eq!(
        navigation.set_default("feed", Some("catalog-note-viewer")),
        None
    );
    assert!(navigation.mock.state().get("windows").is_none());
    assert_eq!(
        navigation.mock.state()["conventions"],
        json!(*MOCK_NAVIGATION_CONVENTIONS)
    );

    let mut catalog = create_mock_catalog_service(MockOptions::default());
    catalog.on_window_destroyed("no-window");
    assert_eq!(catalog.mock.state()["requests"], 0);
}

fn report(service: &MockService, revision: u64, location: Value) -> Value {
    service.dispatch(
        "A",
        &json!({
            "type":"navigation.report", "id":revision.to_string(),
            "report":{"revision":revision, "location":location},
        }),
    )[0]["result"]
        .clone()
}

#[test]
fn pending_revisits_have_a_deadline_and_payload_presence_is_significant() {
    // NAP-NAVIGATION draft #126 requires a finite timeout and distinguishes
    // missing fields. Web exposes manual timeoutRevisit and coalesces {}.
    let options =
        MockOptions::default().with_override("navigation", json!({"revisitTimeoutMs":75}));
    let mut service = create_mock_navigation_service(options);
    let home = json!({"convention":"napplet:home"});
    let with_payload = json!({"convention":"napplet:home", "payload":{}});
    report(&service, 1, home.clone());
    assert_eq!(service.back("A"), None);
    assert_eq!(service.revisit("A", "not-a-visit"), None);
    service.timeout_revisit("A");
    assert_eq!(service.view("A").unwrap()["status"], "current");
    let second = report(&service, 2, with_payload.clone());
    assert_eq!(second["view"]["index"], 1);
    assert_eq!(service.back("A"), Some(home.clone()));
    assert!(service.mock.advance_by(74).is_empty());
    assert_eq!(service.view("A").unwrap()["status"], "pending");
    assert!(service.mock.advance_by(1).is_empty());
    assert_eq!(service.view("A").unwrap()["status"], "uncertain");
    let late = report(&service, 3, home);
    assert_eq!(late["view"]["index"], 2);
    report(&service, 4, Value::Null);
    assert_eq!(service.back("A"), None);
    assert_eq!(service.revisit("A", "visit-2"), Some(with_payload));
    service.on_window_destroyed("A");
    service.mock.advance_by(100);
    assert_eq!(service.view("A").unwrap()["status"], "unreported");
}

#[test]
fn navigation_checks_one_full_parameter_contract_and_rejects_stale_reports() {
    let convention = "napplet:note/open";
    let options = MockOptions::default().with_override(
        "navigation",
        json!({
            "conventions":[
                {"convention":convention, "parameters":["eventId"]},
                {"convention":convention, "parameters":["relays"]},
            ],
        }),
    );
    let service = create_mock_navigation_service(options);
    let first = json!({"convention":convention, "payload":{"eventId":"first"}});
    let second = json!({"convention":convention, "payload":{"relays":["one"]}});
    let both = json!({"convention":convention, "payload":{"eventId":"first", "relays":["one"]}});
    assert_eq!(report(&service, 1, first.clone())["ok"], true);
    assert_eq!(report(&service, 2, second.clone())["ok"], true);
    service.back("A");
    assert_eq!(
        report(&service, 1, first.clone())["view"]["status"],
        "pending"
    );
    assert_eq!(report(&service, 4, both)["error"]["code"], "unsupported");
    assert_eq!(report(&service, 3, first.clone())["error"]["code"], "stale");
    assert_eq!(report(&service, 2, second)["view"]["status"], "uncertain");
    let current = report(&service, 5, first);
    assert_eq!(current["view"]["index"], 2);
    assert_eq!(current["view"]["status"], "current");
    assert_eq!(
        canonical_json(&json!({"b":[1,{"d":null,"c":"x"}],"a":true})),
        r#"{"a":true,"b":[1,{"c":"x","d":null}]}"#
    );
}

#[test]
fn runtime_rejects_spoofed_pushes_and_rechecks_intent_recipients_after_replacement() {
    use kehto_runtime::{Runtime, SessionEntry};

    let mut runtime = Runtime::default();
    let service = create_mock_intent_service(MockOptions::default());
    runtime.register_service("intent", service.clone());
    let source = runtime.register_session(
        SessionEntry::new("source", "tracker", "tracker-hash").with_domains(["intent"]),
    );
    let target = runtime.register_session(
        SessionEntry::new("target", "profile", "profile-hash").with_domains(["intent"]),
    );
    let other = runtime.register_session(
        SessionEntry::new("other", "private", "private-hash").with_domains(["theme"]),
    );
    service.bind_window("source", "catalog-distro-tracker");
    service.bind_window("target", "catalog-profile-viewer");
    let invocation = json!({
        "type":"intent.invoke", "id":"call", "sender":"forged", "windowId":"other",
        "request":{"archetype":"profile","action":"open","convention":"napplet:profile/open","payload":{"pubkey":"alice"}}
    });
    let spoof = json!({"type":"intent.deliver","delivery":{"sender":"forged"}});
    assert!(runtime.handle_bound_message(&source, &spoof).is_empty());
    assert!(runtime.handle_bound_message(&other, &invocation).is_empty());
    let sent = runtime.handle_bound_message(&source, &invocation);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].token, source);
    assert_eq!(sent[0].message["result"]["ok"], true);
    assert_eq!(sent[1].token, target);
    assert_eq!(
        sent[1].message,
        json!({
            "type":"intent.deliver",
            "delivery":{"archetype":"profile","action":"open","convention":"napplet:profile/open",
                        "sender":"catalog-distro-tracker","payload":{"pubkey":"alice"}}
        })
    );

    let replacement = runtime.register_session(
        SessionEntry::new("target", "different", "other-hash").with_domains(["theme"]),
    );
    assert!(!runtime.is_current(&target));
    assert!(runtime.is_current(&replacement));
    let sent = runtime.handle_bound_message(&source, &invocation);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].token, source);
    assert!(service.mock.state()["windows"].get("target").is_none());
    service.bind_window("target", "catalog-profile-viewer");
    assert!(runtime.drain_deliveries().is_empty());
    assert_eq!(service.mock.state()["deliveries"][1]["delivered"], false);

    service.set_default("profile", Some("catalog-profile-viewer"));
    let changes = runtime.drain_deliveries();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].token, source);
    assert_eq!(changes[0].message["type"], "intent.changed");

    let new_target = runtime.register_session(
        SessionEntry::new("new", "profile", "profile-hash").with_domains(["intent"]),
    );
    service.bind_window("new", "catalog-profile-viewer");
    let delivered = runtime.drain_deliveries();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].token, new_target);
    service.bind_window("new", "catalog-profile-viewer");
    assert!(runtime.drain_deliveries().is_empty());
}
