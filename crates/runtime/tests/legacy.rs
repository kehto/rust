//! Legacy gate ordering and a replay of the web runtime at cce65053.

use kehto_rate_limit::legacy::{
    Action, ContentMatcher, Decision, NappletPolicy, Observation, RateLimit, create_firewall_state,
};
use kehto_runtime::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<String>>>;
fn sink(log: &Log) -> WarningSink {
    let log = log.clone();
    Box::new(move |text| log.lock().unwrap().push(text.to_owned()))
}
fn entry() -> SessionEntry {
    SessionEntry::new("sender", "test-napp", "b".repeat(64))
        .with_manifest_key(format!("nip5d:35129:{}:test-napp", "a".repeat(64)))
}

#[test]
fn public_web_denials_match_the_current_nap_contracts() {
    let warnings = Log::default();
    let mut firewall = create_firewall_state(None);
    firewall.set_policy("test-napp", NappletPolicy::Deny);
    let mut host = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(firewall)),
        on_warning: Some(sink(&warnings)),
        ..Default::default()
    });
    let token = host.register_session(entry());
    assert!(warnings.lock().unwrap().is_empty());
    let mut tested = 0;
    for row in include_str!("fixtures/denials.jsonl").lines() {
        let case: Value = serde_json::from_str(row).unwrap();
        let message = &case["message"];
        let actual: Vec<_> = host
            .handle_bound_message(&token, message)
            .into_iter()
            .map(|d| d.message)
            .collect();
        let mut expected = case["replies"].clone();
        // Intentional differences from cce65053. NAP-RESOURCE PR #80 at
        // ae5b9c6 defines no resource.cancel.error and reserves the error field
        // for its machine-readable code. Preserve the web reason as a message.
        match message["type"].as_str().unwrap() {
            "resource.cancel" => expected = json!([]),
            "resource.info" | "resource.bytes" | "resource.bytesMany" => {
                expected[0]["message"] = expected[0]["error"].clone();
                expected[0]["error"] = json!("blocked-by-policy");
            }
            _ => {}
        }
        assert_eq!(json!(actual), expected, "{message}");
        tested += 1;
    }
    assert_eq!(tested, 121);
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    let warning = &warnings[0];
    assert!(warning.contains("FW-RUNTIME-LEGACY-GATE-001"));
    assert!(warning.contains("RuntimeAdapter.permissions"));
    assert!(warning.contains("once per runtime instance"));
    assert!(warning.contains("next minor release"));
    assert!(!warning.contains("test-napp"));
}

#[test]
fn scoped_approvals_take_precedence_and_only_warn_about_real_migration_inputs() {
    for old in [true, false] {
        let warnings = Log::default();
        let permissions = RuntimePermissions::new(PermissionAdapter {
            default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
            ..Default::default()
        })
        .unwrap();
        let mut host = Runtime::new(RuntimeAdapter {
            permissions: Some(permissions),
            get_focus_context: Some(Box::new(|id| {
                assert_eq!(id, "sender");
                FocusContext {
                    focused: false,
                    ms_since_focus_gain: None,
                }
            })),
            on_warning: Some(sink(&warnings)),
            legacy_firewall: old
                .then(|| Box::new(create_firewall_state(None)) as Box<dyn LegacyFirewallAdapter>),
            on_firewall_event: old.then(|| {
                let mut unexpected = sink(&warnings);
                Box::new(move |_: &FirewallEvent<'_>| unexpected("legacy event"))
                    as FirewallObserver
            }),
            ..Default::default()
        });
        let token = host.register_session(entry().with_domains(["theme"]));
        assert!(host.legacy_firewall().is_none());
        for _ in 0..2 {
            let got = host.handle_bound_message(&token, &json!({"type":"theme.get","id":"read"}));
            assert_eq!(got[0].message["type"], "theme.get.result");
        }
        let warnings = warnings.lock().unwrap();
        assert_eq!(warnings.len(), usize::from(old));
        if old {
            assert!(warnings[0].contains("FW-RUNTIME-LEGACY-IGNORED-001"));
            assert!(warnings[0].contains("PermissionAdapter.rate_limiter"));
            assert!(warnings[0].contains("once per runtime instance"));
        }
    }
}

struct UnreachableExtension;
impl ServiceHandler for UnreachableExtension {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("live", "1.0")
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
        panic!("denied extension reached a service")
    }
    fn message_capabilities(&self) -> MessageCapabilities {
        MessageCapabilities::from([("live.post".into(), None)])
    }
}

#[test]
fn prompt_denies_the_initial_message_and_only_changes_future_access() {
    for allowed in [true, false] {
        let mut firewall = create_firewall_state(None);
        firewall.set_policy("test-napp", NappletPolicy::Ask);
        let mut host = Runtime::new(RuntimeAdapter {
            legacy_firewall: Some(Box::new(firewall)),
            ..Default::default()
        });
        host.register_session(entry());
        host.register_consent_handler(Box::new(move |event| {
            assert_eq!(event.verdict.decision, Decision::Prompt);
            assert_eq!(event.window_id, "sender");
            assert!(event.observation.focused);
            Some(allowed)
        }));
        let get = json!({"type":"storage.get","id":"one","key":"pref"});
        let first = host.handle_message("sender", &get);
        assert!(
            first[0].message["error"]
                .as_str()
                .unwrap()
                .contains("ask policy")
        );
        let next = host.handle_message("sender", &get);
        assert_eq!(next[0].message["error"].is_string(), !allowed);
        assert_eq!(next[0].message.get("value").is_some(), allowed);
    }
}

#[test]
fn only_authentic_context_reaches_the_gate_and_extensions_get_no_invented_reply() {
    let observed = Arc::new(Mutex::new(Vec::<Observation>::new()));
    let recorded = observed.clone();
    let mut firewall = create_firewall_state(None);
    firewall.add_matcher(ContentMatcher::new("audit", Action::Flag));
    let mut host = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(firewall)),
        on_firewall_event: Some(Box::new(move |event| {
            recorded.lock().unwrap().push(event.observation.clone())
        })),
        get_focus_context: Some(Box::new(|_| FocusContext {
            focused: false,
            ms_since_focus_gain: Some(230.),
        })),
        ..Default::default()
    });
    let entry = entry().with_domains(["storage", "live"]);
    let id = entry.identity();
    host.register_session(entry);
    host.register_service("live", UnreachableExtension);
    let event = json!({"kind":1,"content":"💡"});
    let request = json!({"type":"storage.get","key":"key","id":"one","event":event,"focused":true,"initKey":"spoof"});
    host.handle_message("unregistered", &request);
    host.revoke(&id, "state:read");
    host.handle_message("sender", &request);
    assert!(observed.lock().unwrap().is_empty());
    host.grant(&id, "state:read");
    assert_eq!(
        host.handle_message("sender", &request)[0].message["value"],
        Value::Null
    );
    host.legacy_firewall()
        .unwrap()
        .set_policy("test-napp", NappletPolicy::Deny);
    assert!(
        host.handle_message("sender", &json!({"type":"live.post","id":"two"}))
            .is_empty()
    );
    let entries = observed.lock().unwrap();
    assert_eq!(entries.len(), 2);
    let first = &entries[0];
    assert_eq!(first.napplet, "test-napp");
    assert_eq!(first.op_class, "state:read");
    assert_eq!(first.init_key.as_deref(), Some("sender"));
    assert_eq!(first.kind, Some(1));
    assert_eq!(first.size, Some(event.to_string().len()));
    assert_eq!(first.ms_since_focus_gain, Some(230.));
    assert!(!first.focused);
    assert_eq!(entries[1].op_class, "live.post");
}

#[test]
fn invalid_budget_does_not_disable_enforcement() {
    let mut firewall = create_firewall_state(None);
    firewall.set_global_rate(
        "test-napp",
        RateLimit {
            capacity: -1.,
            window_ms: 1.,
            action: Action::Block,
        },
    );
    let mut runtime = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(firewall)),
        ..Default::default()
    });
    runtime.register_session(entry());
    let reply = runtime.handle_message("sender", &json!({"type":"storage.keys","id":"bad"}));
    assert_eq!(reply[0].message["error"], "firewall: policy unavailable");
}

fn consent_host(adapter: RuntimeAdapter) -> Runtime {
    let mut gate = create_firewall_state(None);
    gate.set_policy("test-napp", NappletPolicy::Ask);
    let mut host = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(gate)),
        ..adapter
    });
    host.register_session(entry());
    host
}

fn receive_consent(host: &mut Runtime) -> std::sync::mpsc::Receiver<ConsentRequest> {
    let (prompt, dialog) = std::sync::mpsc::channel();
    host.register_consent_handler(Box::new(move |event| {
        let request = event.consent_request().unwrap();
        assert_eq!(request.window_id, "sender");
        assert_eq!(request.napplet, "test-napp");
        assert_eq!(request.pubkey, "");
        prompt.send(request).unwrap();
        None
    }));
    dialog
}

fn read_preference(host: &mut Runtime) -> Value {
    let get = json!({"type":"storage.get","id":"a1","key":"theme","windowId":"untrusted"});
    host.handle_message("sender", &get)[0].message.clone()
}

#[test]
fn a_deferred_decision_wakes_the_runtime_and_persists_only_for_future_requests() {
    use kehto_rate_limit::legacy::{FirewallPersistence, deserialize};
    use std::sync::mpsc::channel;
    struct Settings(Log);
    impl FirewallPersistence for Settings {
        fn load(&mut self) -> std::io::Result<Option<String>> {
            Ok(None)
        }
        fn persist(&mut self, serialized: &str) -> std::io::Result<()> {
            self.0.lock().unwrap().push(serialized.to_string());
            Ok(())
        }
    }
    for allowed in [true, false] {
        let records = Log::default();
        let mut gate = create_firewall_state(Some(Box::new(Settings(records.clone()))));
        gate.set_policy("test-napp", NappletPolicy::Ask);
        let (wake, wakes) = channel();
        let mut host = Runtime::new(RuntimeAdapter {
            legacy_firewall: Some(Box::new(gate)),
            on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
            on_firewall_event: Some(Box::new(|event| assert!(event.consent_request().is_none()))),
            ..Default::default()
        });
        host.register_session(entry());
        let prompts = receive_consent(&mut host);
        let first = read_preference(&mut host);
        assert!(first["error"].as_str().unwrap().contains("ask policy"));
        let answer = prompts.try_recv().unwrap();
        // Unrelated registrations and repeated arrivals never supersede the dialog.
        host.register_session(SessionEntry::new("peer", "other", "b"));
        assert_eq!(read_preference(&mut host), first);
        assert!(prompts.try_recv().is_err());
        assert!(wakes.try_recv().is_err());
        let duplicate = answer.clone();
        assert!(
            std::thread::spawn(move || answer.resolve(allowed))
                .join()
                .unwrap()
        );
        assert!(!duplicate.resolve(!allowed));
        wakes.try_recv().unwrap();
        assert!(wakes.try_recv().is_err());
        assert!(records.lock().unwrap().is_empty());
        if allowed {
            assert!(host.poll().is_empty());
            assert_eq!(records.lock().unwrap().len(), 1);
        }
        let future = read_preference(&mut host);
        assert_eq!(future.get("value").is_some(), allowed);
        assert_eq!(future["error"].is_string(), !allowed);
        assert!(prompts.try_recv().is_err());
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(
            deserialize(&records[0]).napplets["test-napp"].policy,
            Some(if allowed {
                NappletPolicy::Allow
            } else {
                NappletPolicy::Deny
            })
        );
    }
}

#[test]
fn stale_consent_never_grants_a_replacement_or_overwrites_a_manual_policy() {
    let mut host = consent_host(RuntimeAdapter::default());
    let first = read_preference(&mut host);
    assert!(first["error"].as_str().unwrap().contains("ask policy"));
    host.register_consent_handler(Box::new(|_| None));
    assert_eq!(read_preference(&mut host), first);
    let mut prompts = receive_consent(&mut host);
    for action in [
        "dismiss",
        "callback",
        "registration",
        "revoke",
        "manual",
        "destroy",
    ] {
        assert_eq!(read_preference(&mut host), first);
        let request = prompts.try_recv().unwrap();
        match action {
            "dismiss" => {
                drop(request);
                continue;
            }
            "callback" => prompts = receive_consent(&mut host),
            "registration" => {
                host.register_session(entry());
            }
            "revoke" => {
                host.revoke(&entry().identity(), "state:read");
                host.grant(&entry().identity(), "state:read");
            }
            "manual" => host
                .legacy_firewall()
                .unwrap()
                .set_policy("test-napp", NappletPolicy::Ask),
            _ => host.destroy(),
        }
        assert!(!request.resolve(true));
    }
}

#[test]
fn an_immediate_answer_consumes_the_retained_request() {
    let mut host = consent_host(RuntimeAdapter::default());
    let (tx, rx) = std::sync::mpsc::channel();
    host.register_consent_handler(Box::new(move |event| {
        tx.send(event.consent_request().unwrap()).unwrap();
        Some(false)
    }));
    assert!(
        read_preference(&mut host)["error"]
            .as_str()
            .unwrap()
            .contains("ask policy")
    );
    assert!(!rx.try_recv().unwrap().resolve(true));
    assert!(read_preference(&mut host)["error"].is_string());
}
