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
    fn plan_relay_operation(
        &mut self,
        _: &str,
        msg: &Value,
    ) -> Option<Result<RelayOperationPlan, String>> {
        Some(Ok(RelayOperationPlan {
            operation: msg["type"].as_str().unwrap()[6..].to_string(),
            relay_urls: vec!["wss://relay.example".into()],
            local_only: false,
        }))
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
    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        self.requests.lock().unwrap().push(message.clone());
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

// NAP-RELAY #2 at 9f30b35 leaves network selection to the shell. Failure
// envelopes captured from a planner-only provider on kehto/web cce65053.
#[test]
fn planner_only_services_must_never_ignore_the_approved_destination_snapshot() {
    #[derive(Default)]
    struct Planner {
        planned: Vec<Value>,
        executed: Vec<Value>,
    }
    impl ServiceHandler for Planner {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("relay", "1")
        }

        fn plan_relay_operation(
            &mut self,
            _: &str,
            message: &Value,
        ) -> Option<Result<RelayOperationPlan, String>> {
            self.planned.push(message.clone());
            Some(Ok(RelayOperationPlan {
                operation: message["type"].as_str().unwrap()[6..].to_string(),
                relay_urls: vec!["wss://relay.example".into()],
                local_only: false,
            }))
        }

        fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
            self.executed.push(message.clone());
        }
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
    // Web checks the executor property before planning (zero plans, signer
    // lookups and signatures). Rust reaches its default method at execution.
    // No signed event may reach the ordinary service handler or applet.
    assert_eq!(planner.planned.len(), 3);
    assert_eq!(signatures.load(Ordering::SeqCst), 1);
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
        planner.execute_relay_operation(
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
        planner.execute_relay_operation("active", &msg, &plan, &cancelled, &mut |reply| {
            replies.push(reply)
        });
        assert_eq!(replies.len(), 1);
    }
    assert!(planner.executed.is_empty());
}
