//! Runtime integration vectors also exercised by web's dispatch.test.ts.

use kehto_runtime::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn session(window: &str) -> SessionEntry {
    SessionEntry::new(window, "test-napp", "b".repeat(64))
        .with_manifest_key(format!("nip5d:35129:{}:test-napp", "a".repeat(64)))
}

#[derive(Default, Clone)]
struct Recorder {
    context: Arc<Mutex<Option<ServiceRuntimeContext>>>,
    events: Arc<Mutex<Vec<String>>>,
    notifications: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Recorder {
    fn log(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }
    fn context(&self) -> ServiceRuntimeContext {
        self.context.lock().unwrap().clone().unwrap()
    }
    fn enqueue(&self, window: &str, msg: Value) {
        self.notifications
            .lock()
            .unwrap()
            .push((window.into(), msg));
    }
}

impl ServiceHandler for Recorder {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("probe", "1.0.0")
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        *self.context.lock().unwrap() = Some(context);
        self.log("attach".into());
    }
    fn on_window_destroyed(&mut self, id: &str) {
        self.log(format!("retire {id}"));
    }
    fn on_capability_revoked(&mut self, id: &str, cap: Option<&str>) {
        self.log(format!("revoke {id} {}", cap.unwrap_or("all")));
    }
    fn on_unregistered(&mut self) {
        self.log("detach".into());
    }
    fn message_capabilities(&self) -> MessageCapabilities {
        MessageCapabilities::from([
            ("probe.lookup".into(), Some("identity:read".into())),
            ("probe.open".into(), None),
            ("probe.bad".into(), Some("fake".into())),
        ])
    }
    fn push_capabilities(&self) -> MessageCapabilities {
        MessageCapabilities::from([("probe.changed".into(), Some("theme:read".into()))])
    }
    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        self.log(format!("{} {window}", msg["type"].as_str().unwrap()));
        // A handler may not answer on another service's wire or send a request.
        send(json!({"type":"storage.get.result","id":msg["id"]}));
        send(json!({"type":"keys.forward"}));
        send(json!({"type":"probe.","id":msg["id"]}));
        send(json!({"type":format!("{}.result",msg["type"].as_str().unwrap()),"id":msg["id"]}));
    }
    fn on_permission_denied(
        &mut self,
        _: &str,
        msg: &Value,
        reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        send(json!({"type":"probe.denied","id":msg["id"],"error":reason}));
    }
    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for (window, msg) in self.notifications.lock().unwrap().drain(..) {
            send(&window, msg);
        }
    }
}

#[test]
fn the_transport_establishes_authority_before_any_service_acl_or_warning() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let warn = warnings.clone();
    let mut runtime = create_runtime(RuntimeAdapter {
        on_acl_check: Some(Box::new(move |identity, decision| {
            log.lock()
                .unwrap()
                .push((identity.clone(), decision.clone()))
        })),
        on_warning: Some(Box::new(move |text| {
            warn.lock().unwrap().push(text.to_owned())
        })),
        acl_default_policy: DefaultPolicy::Restrictive,
        ..Default::default()
    });
    let request = json!({"type":"storage.get","id":"secret","key":"pref","windowId":"privileged"});
    assert!(runtime.handle_message("first", &request).is_empty());
    let first = runtime.register_session(session("first").with_domains(["theme"]));
    for raw in [
        Value::Null,
        json!("string"),
        json!({"type":3}),
        json!(true),
        json!(["AUTH", "challenge"]),
        json!({"type":"noDot"}),
        json!({"type":"theme."}),
        json!({"type":"unknown.action"}),
        request.clone(),
    ] {
        assert!(runtime.handle_bound_message(&first, &raw).is_empty());
    }
    assert!(warnings.lock().unwrap().is_empty());
    for _ in 0..2 {
        assert!(
            runtime
                .handle_message("first", &json!({"type":"theme.changed","secret":"private"}))
                .is_empty()
        );
    }
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(warnings.lock().unwrap().len(), 1);
    assert!(!warnings.lock().unwrap()[0].contains("private"));
    let entry = session("first");
    let identity = entry.identity();
    let second = runtime.register_session(entry);
    assert!(!runtime.destroy_bound_window(&first));
    assert!(runtime.handle_bound_message(&first, &request).is_empty());
    assert!(runtime.is_current(&second));
    assert!(runtime.session_registry().is_registered("first"));
    let result = runtime.handle_bound_message(&second, &request);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].token, second);
    assert_eq!(result[0].window_id, "first");
    assert_eq!(
        result[0].message,
        json!({"type":"storage.get.result","id":"secret","error":"denied: state:read"})
    );
    assert_eq!(calls.lock().unwrap()[0].0, identity);
    assert!(!calls.lock().unwrap()[0].1.allowed);
    assert!(!runtime.grant(&identity, "unknown"));
    assert!(!runtime.revoke(&identity, "unknown"));
    assert!(runtime.grant(&identity, "state:read"));
    assert!(runtime.check_acl(&identity, "state:read"));
    assert!(runtime.set_state_quota(&identity, 1024).is_ok());
    assert_eq!(runtime.acl_state().get_state_quota(&identity), 1024);
    assert!(runtime.persist_acl());
    assert_eq!(
        runtime.handle_message("first", &request)[0].message["value"],
        Value::Null
    );
    assert!(calls.lock().unwrap()[1].1.allowed);
    runtime.block(&identity);
    assert!(runtime.is_blocked(&identity));
    assert!(runtime.handle_message("first", &request).is_empty());
    runtime.unblock(&identity);
    assert!(!runtime.is_blocked(&identity));
    assert!(runtime.destroy_bound_window(&second));
    assert!(!runtime.destroy_bound_window(&second));
    assert!(runtime.get_inc_endpoint_id("first").is_none());
}

#[test]
fn service_lifetimes_and_deferred_replies_belong_to_one_attachment_and_one_window() {
    let handler = Recorder::default();
    let mut services = ServiceRegistry::new();
    services.insert("theme".into(), Box::new(handler.clone()));
    let mut runtime = create_runtime(RuntimeAdapter {
        services,
        ..Default::default()
    });
    let id = session("a").identity();
    assert_eq!(runtime.list_services(), ["theme"]);
    assert_eq!(
        runtime.service_descriptor("theme").unwrap(),
        handler.descriptor()
    );
    assert!(runtime.has_service("theme"));
    let entry = session("a").with_domains(["theme", "keys"]);
    let first = runtime.register_session(entry.clone());
    let old = handler.context().endpoint("a").unwrap();
    let theme = json!({"type":"theme.get","id":"read"});
    assert_eq!(runtime.handle_bound_message(&first, &theme).len(), 1);
    assert!(old.reply(json!({"type":"theme.get.result","id":"later"})));
    let second = runtime.register_session(entry);
    assert_ne!(first, second);
    assert!(!old.is_current());
    assert!(runtime.poll().is_empty());
    let current = handler.context().endpoint("a").unwrap();
    assert!(current.reply(json!({"type":"theme.get.result","id":"one"})));
    assert_eq!(runtime.poll()[0].message["id"], "one");
    handler.enqueue("a", json!({"type":"theme.changed"}));
    handler.enqueue("a", json!({"type":"keys.bindings"}));
    handler.enqueue("missing", json!({"type":"theme.changed"}));
    let deliveries = runtime.poll();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].message["type"], "theme.changed");
    assert!(runtime.revoke(&id, "state:write"));
    assert!(current.is_current());
    assert!(current.push(json!({"type":"theme.changed"})));
    assert!(runtime.revoke(&id, "theme:read"));
    assert!(!current.is_current());
    assert!(runtime.poll().is_empty());
    assert!(
        runtime
            .send_to_eligible_napplet("a", &json!({"type":"theme.changed"}))
            .is_none()
    );
    assert!(
        runtime
            .send_to_eligible_napplet("a", &json!({"type":"identity.changed"}))
            .is_none()
    );
    runtime.grant(&id, "theme:read");
    let renewed = handler.context().endpoint("a").unwrap();
    runtime.register_service("theme", Recorder::default());
    assert!(!renewed.is_current());
    assert_eq!(
        *handler.events.lock().unwrap(),
        [
            "attach",
            "theme.get a",
            "retire a",
            "revoke a state:write",
            "revoke a theme:read",
            "detach"
        ]
    );
    runtime.unregister_session("a");
    runtime.unregister_service("theme");
    assert!(!runtime.has_service("theme"));
    assert!(!runtime.is_destroyed());
    runtime.destroy();
    runtime.destroy();
    assert!(runtime.is_destroyed());
    runtime.register_service("theme", handler);
    assert!(!runtime.has_service("theme"));
    let dead = runtime.register_session(session("a"));
    assert!(!runtime.is_current(&dead));
}

#[test]
fn only_explicitly_exposed_extensions_can_consume_declared_requests_and_pushes() {
    let mut runtime = Runtime::default();
    let entry = session("a");
    let id = entry.identity();
    runtime.register_session(entry.clone());
    let probe = Recorder::default();
    runtime.register_service("probe", probe.clone());
    let lookup = json!({"type":"probe.lookup","id":"one"});
    assert!(runtime.handle_message("a", &lookup).is_empty());
    runtime.register_session(entry.with_domains(["probe", "uninstalled", "shell", "signer"]));
    for kind in [
        "uninstalled.action",
        "probe.bad",
        "probe.unrecognized",
        "probe.changed",
        "shell.ready",
        "signer.sign",
    ] {
        assert!(
            runtime
                .handle_message("a", &json!({"type":kind}))
                .is_empty()
        );
    }
    assert_eq!(
        runtime.handle_message("a", &lookup)[0].message,
        json!({"type":"probe.lookup.result","id":"one"})
    );
    let push = json!({"type":"probe.changed"});
    assert!(runtime.send_to_eligible_napplet("a", &push).is_some());
    let endpoint = probe.context().endpoint("a").unwrap();
    runtime.revoke(&id, "theme:read");
    assert!(!endpoint.is_current());
    assert!(runtime.send_to_eligible_napplet("a", &push).is_none());
    runtime.revoke(&id, "identity:read");
    assert!(runtime.handle_message("a", &lookup).is_empty());
    assert_eq!(
        runtime
            .handle_message("a", &json!({"type":"probe.open","id":"o"}))
            .len(),
        1
    );
    runtime.block(&id);
    assert!(probe.context().endpoint("a").is_none());
}

#[test]
fn host_identity_hook_and_safe_fallbacks_preserve_the_request_id() {
    let hotkeys = Arc::new(Mutex::new(Vec::new()));
    let keys = hotkeys.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        identity: Some(Box::new(|id| {
            assert_eq!(id, "trusted");
            (
                "a".repeat(64),
                json!({"wss://relay.example":{"read":true,"write":false}}),
            )
        })),
        hotkeys: Some(Box::new(move |id, key| {
            keys.lock().unwrap().push((id.to_owned(), key.clone()))
        })),
        ..Default::default()
    });
    runtime.register_session(session("trusted"));
    for (kind, key, expected) in [
        ("identity.getPublicKey", "pubkey", json!("a".repeat(64))),
        (
            "identity.getRelays",
            "relays",
            json!({"wss://relay.example":{"read":true,"write":false}}),
        ),
        ("identity.getProfile", "profile", Value::Null),
        ("identity.getFollows", "pubkeys", json!([])),
        ("identity.getList", "entries", json!([])),
        ("identity.getBadges", "badges", json!([])),
        ("identity.getZaps", "zaps", json!([])),
        (
            "theme.get",
            "theme",
            json!({"colors":{"background":"#0a0a0a","text":"#e0e0e0","primary":"#7aa2f7"}}),
        ),
        (
            "intent.available",
            "availability",
            json!({"archetype":"profile","available":false,"candidates":[],"hasDefault":false}),
        ),
        ("intent.handlers", "handlers", json!([])),
        (
            "intent.invoke",
            "result",
            json!({"ok":false,"archetype":"profile","action":"open","handled":false,"error":"no handler"}),
        ),
        ("keys.registerAction", "actionId", json!("new-note")),
        ("media.session.create", "error", json!("missing owner")),
        ("count.query", "error", json!("count-unavailable")),
    ] {
        let request = json!({"type":kind,"id":"one","action":{"id":"new-note"},"filters":[{"kinds":[1]}],
                           "archetype":"profile","request":{"archetype":"profile"}});
        let result = runtime.handle_message("trusted", &request);
        assert_eq!(result.len(), 1, "{kind}");
        let msg = &result[0].message;
        assert_eq!(msg["type"], format!("{kind}.result"));
        assert_eq!(msg["id"], "one");
        assert_eq!(msg.get(key), Some(&expected), "{kind}");
    }
    for (owner, error) in [
        ("napplet", "media service unavailable"),
        ("shell", "unsupported owner mode"),
    ] {
        let msg = json!({"type":"media.session.create","id":"one","owner":owner});
        assert_eq!(
            runtime.handle_message("trusted", &msg)[0].message["error"],
            error
        );
    }
    assert!(
        runtime
            .handle_message(
                "trusted",
                &json!({"type":"keys.forward","windowId":"spoof","key":"f","code":"KeyF",
                        "ctrl":true,"alt":false,"shift":true,"meta":false,"metaKey":true})
            )
            .is_empty()
    );
    assert_eq!(hotkeys.lock().unwrap()[0].0, "trusted");
    assert_eq!(
        hotkeys.lock().unwrap()[0].1,
        json!({
            "key":"f","code":"KeyF","ctrlKey":true,"altKey":false,"shiftKey":true,"metaKey":false
        })
    );
    assert!(
        runtime
            .handle_message("trusted", &json!({"type":"common.react"}))
            .is_empty()
    );
    assert!(!route_service_message(
        &mut ServiceRegistry::new(),
        "trusted",
        &Value::Null,
        &mut |_| panic!("unexpected delivery")
    ));
}

#[test]
fn notifications_without_a_host_service_report_their_actual_status() {
    let mut runtime = Runtime::default();
    runtime.register_session(session("tab").with_domains(["notify"]));
    let permission = json!({"type":"notify.permission.request","id":"p1"});
    let denied = json!({"type":"notify.permission.result","id":"p1","granted":false});
    assert_eq!(
        runtime.handle_message("tab", &permission)[0].message,
        denied
    );
    let request = json!({"type":"notify.send","id":"n3","notification":{"title":"Hi"}});
    let failed =
        json!({"type":"notify.send.result","id":"n3","error":"notification service unavailable"});
    assert_eq!(runtime.handle_message("tab", &request)[0].message, failed);
    assert!(
        runtime
            .handle_message(
                "tab",
                &json!({"type":"notify.dismiss","notificationId":"unknown"})
            )
            .is_empty()
    );
}

#[test]
fn adopting_a_pool_never_delivers_to_an_unregistered_reader() {
    let mut relay = RelayHandler::default();
    let subscription = json!({
        "type":"relay.subscribe", "id":"a1", "subId":"status",
        "filters":[{"kinds":[29000],"#t":["sync"]}]
    });
    let mut setup = Vec::new();
    relay.handle_message("retired", &subscription, None, &mut |event| {
        setup.push(event)
    });
    assert_eq!(setup[0]["type"], "relay.eose");
    let mut runtime = Runtime::new(RuntimeAdapter {
        relay,
        ..Default::default()
    });
    let active = runtime.register_session(session("active").with_domains(["relay"]));
    runtime.handle_bound_message(&active, &subscription);
    let events = runtime.inject_event("sync", &json!({"state":"ready"}));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].token, active);
    assert_eq!(events[0].message["type"], "relay.event");
    // The host can reuse an address that the standalone handler used. The
    // replacement has the relay interface but never opened this subscription.
    runtime.register_session(session("retired").with_domains(["relay"]));
    let next = runtime.inject_event("sync", &json!({"state":"busy"}));
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].token, active);
}

#[test]
fn native_inc_and_relay_dispatch_apply_source_target_and_revocation_checks() {
    let mut runtime = Runtime::default();
    let mut sender = session("from");
    sender.d_tag = "source".into();
    runtime.register_session(sender);
    let receiver = session("to");
    let id = receiver.identity();
    runtime.register_session(receiver);
    let address = runtime.get_inc_endpoint_id("to").unwrap();
    let open = json!({"type":"inc.channel.open","id":"open","target":address});
    let pair = runtime.handle_message("from", &open);
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].message["type"], "inc.channel.opened");
    assert_eq!(pair[0].window_id, "to");
    let subscribe = json!({"type":"relay.subscribe","subId":"local","filters":[{"kinds":[29000]}]});
    let _ = runtime.handle_message("to", &subscribe);
    let event = runtime.inject_event("status", &json!({"status":"online"}));
    assert_eq!(event.len(), 1);
    assert_eq!(event[0].message["type"], "relay.event");
    assert_eq!(event[0].window_id, "to");
    runtime.revoke(&id, "relay:read");
    let terminal = runtime.poll();
    assert!(terminal.iter().any(|d| d.message["type"] == "relay.closed"));
    assert!(
        terminal
            .iter()
            .any(|d| d.message["type"] == "inc.channel.closed")
    );
    assert!(runtime.inject_event("status", &json!(null)).is_empty());
    assert!(runtime.handle_message("from", &open)[0].message["error"].is_string());
    let relay = Recorder::default();
    runtime.register_service("relay", relay.clone());
    relay.enqueue(
        "from",
        json!({"type":"relay.publish.result","id":"unknown","ok":true}),
    );
    relay.enqueue("from", json!({"type":"relay.eose","subId":"unknown"}));
    assert!(runtime.poll().is_empty());
    runtime.unregister_service("relay");
}

#[test]
fn queued_pushes_are_filtered_at_the_last_delivery_boundary() {
    let mut runtime = Runtime::default();
    runtime.register_session(session("keys-only").with_domains(["keys"]));
    runtime.register_session(session("sender").with_domains(["theme", "relay"]));
    let handler = Recorder::default();
    runtime.register_service("theme", handler.clone());
    handler.enqueue("keys-only", json!({"type":"theme.changed"}));
    handler.enqueue(
        "sender",
        json!({"type":"theme.get.result","id":"unsolicited"}),
    );
    let relay = Recorder::default();
    runtime.register_service("relay", relay.clone());
    relay.enqueue(
        "sender",
        json!({"type":"relay.publish.error","id":"unknown"}),
    );
    relay.enqueue("sender", json!({"type":"relay.forged"}));
    assert!(runtime.poll().is_empty());
}

#[test]
fn failed_service_setup_cannot_leave_an_attached_endpoint_or_dispatch_path() {
    struct Broken(Recorder);
    impl ServiceHandler for Broken {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("broken", "1")
        }
        fn on_registered(&mut self, context: ServiceRuntimeContext) {
            self.0.on_registered(context);
            panic!("attachment aborted")
        }
        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
            panic!("failed service still reachable")
        }
    }
    let mut runtime = Runtime::default();
    runtime.register_session(session("tab"));
    let witness = Recorder::default();
    runtime.register_service("theme", Broken(witness.clone()));
    assert!(!runtime.has_service("theme"));
    assert!(witness.context().endpoint("tab").is_none());
    let replies = runtime.handle_message("tab", &json!({"type":"theme.get","id":"read"}));
    assert_eq!(replies[0].message["type"], "theme.get.result");
}
