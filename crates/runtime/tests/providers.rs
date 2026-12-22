//! Both provider names in web RuntimeAdapter.relayPool are independently addressable.

use kehto_runtime::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Provider {
    attached: Arc<Mutex<Option<ServiceRuntimeContext>>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Provider {
    fn endpoint(&self) -> Option<ServiceEndpoint> {
        self.attached.lock().unwrap().as_ref()?.endpoint("active")
    }
    fn calls(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl ServiceHandler for Provider {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay-pool", "1")
    }
    fn on_registered(&mut self, c: ServiceRuntimeContext) {
        *self.attached.lock().unwrap() = Some(c);
    }
    fn on_unregistered(&mut self) {
        *self.attached.lock().unwrap() = None;
    }
    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        self.requests.lock().unwrap().push(message.clone());
    }
}

impl RelayPlanningServiceHandler for Provider {
    fn plan_relay_operation(&mut self, _: &str, msg: &Value) -> Result<RelayOperationPlan, String> {
        Ok(RelayOperationPlan {
            operation: msg["type"].as_str().unwrap()[6..].to_string(),
            relay_urls: vec!["wss://relay.example".into()],
            local_only: false,
        })
    }
    fn execute_relay_operation(
        &mut self,
        window: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        assert_eq!(plan.relay_urls, ["wss://relay.example"]);
        assert!(!signal.aborted());
        self.handle_message(window, message, send);
    }
}

#[test]
fn activating_or_removing_the_primary_provider_invalidates_only_prior_service_work() {
    let entry = SessionEntry::new("active", "news", "a".repeat(64)).with_domains(["relay"]);
    let mut runtime = Runtime::default();
    let token = runtime.register_session(entry.clone());
    let pool = Provider::default();
    runtime.register_service("relay-pool", pool.clone());
    let old = pool.endpoint().unwrap();
    let request =
        json!({"type":"relay.subscribe","id":"r","subId":"news","filters":[{"kinds":[1]}]});
    let eose = json!({"type":"relay.eose","subId":"news"});
    assert!(runtime.handle_bound_message(&token, &request).is_empty());
    assert_eq!(pool.calls(), 1);
    assert!(old.reply(eose.clone()));
    assert_eq!(runtime.poll()[0].message, eose);
    let primary = Provider::default();
    runtime.register_service("relay", primary.clone());
    assert!(!old.is_current());
    assert!(pool.endpoint().is_none());
    assert_eq!(runtime.list_services(), ["relay", "relay-pool"]);
    assert!(runtime.handle_message("active", &request).is_empty());
    assert_eq!(pool.calls(), 1);
    assert_eq!(primary.calls(), 1);
    let active = primary.endpoint().unwrap();
    assert!(active.reply(eose.clone()));
    assert_eq!(runtime.poll()[0].message, eose);
    runtime.revoke(&entry.identity(), "theme:read");
    assert!(active.is_current());
    runtime.unregister_service("relay");
    assert!(!active.is_current());
    assert!(runtime.handle_message("active", &request).is_empty());
    assert_eq!(pool.calls(), 2);
    assert!(pool.endpoint().unwrap().reply(eose.clone()));
    assert_eq!(runtime.poll()[0].message, eose);
    assert!(!old.reply(eose));
    runtime.revoke(&entry.identity(), "relay:read");
    assert_eq!(runtime.poll()[0].message["type"], "relay.closed");
}

#[test]
fn a_standby_provider_cannot_receive_requests_or_cancel_the_active_session() {
    let mut runtime = Runtime::default();
    let primary = Provider::default();
    let pool = Provider::default();
    runtime.register_service("relay", primary.clone());
    runtime.register_service("relay-pool", pool.clone());
    runtime.register_session(SessionEntry::new("active", "news", "a".repeat(64)));
    let request =
        json!({"type":"relay.subscribe","id":"r","subId":"news","filters":[{"kinds":[1]}]});
    runtime.handle_message("active", &request);
    assert!(pool.endpoint().is_none());
    assert_eq!(primary.calls(), 1);
    runtime.unregister_service("relay-pool");
    assert!(
        primary
            .endpoint()
            .unwrap()
            .reply(json!({"type":"relay.eose","subId":"news"}))
    );
    assert_eq!(runtime.poll()[0].message["type"], "relay.eose");
    assert!(
        runtime
            .handle_message("active", &json!({"type":"relay-pool.subscribe"}))
            .is_empty()
    );
}

struct Signer(Arc<AtomicUsize>);
impl RelaySigner for Signer {
    fn sign_event(&mut self, _: &str, event: &Value) -> Result<Value, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let mut signed = event.clone();
        signed["id"] = json!("a".repeat(64));
        Ok(signed)
    }
}

// NAP-RELAY #2 at 9f30b35 leaves network selection to the shell. Failure
// envelopes captured from a planner-only provider on kehto/web cce65053.
#[test]
fn services_without_paired_execution_are_refused_before_signing() {
    #[derive(Default)]
    struct Planner {
        executed: Vec<Value>,
    }
    impl ServiceHandler for Planner {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("relay", "1")
        }

        fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
            self.executed.push(message.clone());
        }
    }

    let warnings = Arc::new(Mutex::new(Vec::new()));
    let observed = warnings.clone();
    let signatures = Arc::new(AtomicUsize::new(0));
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(|| 1_234_567_890),
        warn: Box::new(move |warning| observed.lock().unwrap().push(warning)),
        signer: Some(Box::new(Signer(signatures.clone()))),
        ..Default::default()
    });
    let mut planner = Planner::default();
    let mut replies = Vec::new();
    for message in [
        json!({"type":"relay.subscribe","id":"r","subId":"news","filters":[{"kinds":[1]}]}),
        json!({"type":"relay.publish","id":"write","event":{"kind":1,"content":"hello","created_at":1_234_567_890,"tags":[]}}),
        json!({"type":"relay.query","id":"read","filters":[{"kinds":[1]}]}),
    ] {
        handler.handle_message("active", &message, Some(&mut planner), &mut |reply| {
            replies.push(reply)
        });
    }
    // Web refuses an incomplete service before obtaining the signer. The Rust
    // trait makes a planner without an executor impossible to expose.
    assert!(!is_relay_planning_service_handler(&mut planner));
    assert!(is_relay_planning_service_handler(&mut Provider::default()));
    assert_eq!(signatures.load(Ordering::SeqCst), 0);
    assert!(planner.executed.is_empty());
    assert_eq!(
        replies,
        [
            json!({"type":"relay.closed","subId":"news","reason":"relay service requires explicit planned execution"}),
            json!({"type":"relay.publish.result","id":"write","ok":false,"error":"relay operation requires explicit planned execution"}),
            json!({"type":"relay.query.result","id":"read","error":"relay service requires explicit planned execution"}),
        ]
    );
    let warnings = warnings.lock().unwrap();
    let mut missing = warnings
        .iter()
        .filter(|w| w.contains("FW-RELAY-SERVICE-LEGACY-001"));
    let first = missing.next().unwrap();
    assert!(first.contains("execute_relay_operation"));
    assert!(first.contains("once per relay handler"));
    assert!(missing.next().is_none());
    assert!(handler.get_subscriptions().is_empty());

    // Neither an empty destination list nor a mismatched local flag alone
    // makes a plan safe to pass to the ordinary local handler.
    let msg = json!({"type":"relay.subscribe","subId":"other","filters":[]});
    for (local_only, relay_urls) in [(false, vec![]), (true, vec!["wss://relay.example".into()])] {
        let plan = RelayOperationPlan {
            operation: "subscribe".into(),
            local_only,
            relay_urls,
        };
        replies.clear();
        execute_local_relay_operation(
            &mut planner,
            "active",
            &msg,
            &plan,
            &ApprovalSignal::default(),
            &mut |reply| replies.push(reply),
        );
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["type"], "relay.closed");
        assert_eq!(replies[0]["subId"], "other");
        let cancelled = ApprovalSignal::default();
        cancelled.cancel();
        execute_local_relay_operation(
            &mut planner,
            "active",
            &msg,
            &plan,
            &cancelled,
            &mut |reply| replies.push(reply),
        );
        assert_eq!(replies.len(), 1);
    }
    assert!(planner.executed.is_empty());
}

#[test]
fn a_cache_only_executor_cannot_pass_network_work_to_an_ordinary_handler() {
    struct CacheOnly;
    impl ServiceHandler for CacheOnly {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("relay", "1")
        }
        fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
            Some(self)
        }
        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
            panic!("an unstarted network reader must never require cleanup");
        }
    }
    impl RelayPlanningServiceHandler for CacheOnly {
        fn plan_relay_operation(
            &mut self,
            _: &str,
            _: &Value,
        ) -> Result<RelayOperationPlan, String> {
            // Simulate misconfigured routing on an otherwise complete service.
            Ok(RelayOperationPlan {
                operation: "subscribe".into(),
                local_only: false,
                relay_urls: vec!["wss://relay.example".into()],
            })
        }
        fn execute_relay_operation(
            &mut self,
            id: &str,
            message: &Value,
            plan: &RelayOperationPlan,
            signal: &ApprovalSignal,
            send: &mut dyn FnMut(Value),
        ) {
            execute_local_relay_operation(self, id, message, plan, signal, send);
        }
    }

    let warnings = Arc::new(Mutex::new(Vec::new()));
    let observed = warnings.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(|| 1_234_567_890),
        warn: Box::new(move |warning| observed.lock().unwrap().push(warning)),
        signer: Some(Box::new(Signer(Arc::default()))),
        ..Default::default()
    });
    let mut service: Box<dyn ServiceHandler> = Box::new(CacheOnly);
    assert!(is_relay_planning_service_handler(&mut service));
    let mut replies = Vec::new();
    for message in [
        json!({"type":"relay.query","id":"read","filters":[{"kinds":[1]}]}),
        json!({"type":"relay.publish","id":"write","event":{"kind":1,"content":"hello","created_at":1_234_567_890,"tags":[]}}),
    ] {
        handler.handle_message("active", &message, Some(&mut service), &mut |reply| {
            replies.push(reply)
        });
    }
    assert_eq!(
        replies,
        [
            json!({"type":"relay.query.result","id":"read","error":"relay service requires explicit planned execution"}),
            json!({"type":"relay.publish.result","id":"write","ok":false,"error":"relay operation requires explicit planned execution"}),
        ]
    );
    assert!(handler.get_subscriptions().is_empty());
    let warnings = warnings.lock().unwrap();
    assert_eq!(
        warnings
            .iter()
            .filter(|m| m.contains("FW-RELAY-SERVICE-LEGACY-001"))
            .count(),
        1
    );
}

#[test]
fn a_retired_external_plan_cannot_probe_the_replacement_provider() {
    struct Incomplete(usize);
    impl ServiceHandler for Incomplete {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("relay", "1")
        }
        fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
            self.0 += 1;
            None
        }
        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
            panic!("never authorized");
        }
    }
    let mut service = Incomplete(0);
    let mut handler = RelayHandler::default();
    let request =
        json!({"type":"relay.subscribe","id":"r","subId":"news","filters":[{"kinds":[1]}]});
    let plan = RelayOperationPlan {
        operation: "subscribe".into(),
        local_only: false,
        relay_urls: vec!["wss://relay.example".into()],
    };
    for retired in [true, false] {
        let ticket = handler
            .begin_relay_plan("w", &request, &mut |_| unreachable!())
            .unwrap();
        if retired {
            handler.destroy_window("w");
        }
        let mut replies = Vec::new();
        handler.complete_relay_plan(
            ticket,
            Ok(plan.clone()),
            Some(&mut service),
            None,
            &mut |m| replies.push(m),
        );
        assert_eq!(service.0, usize::from(!retired));
        if retired {
            assert!(replies.is_empty());
        } else {
            assert_eq!(
                replies,
                [
                    json!({"type":"relay.closed","subId":"news","reason":"relay service requires explicit planned execution"})
                ]
            );
        }
    }
}
