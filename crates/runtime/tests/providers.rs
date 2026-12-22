//! Both provider names in web RuntimeAdapter.relayPool are independently addressable.

use kehto_runtime::*;
use serde_json::{Value, json};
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
