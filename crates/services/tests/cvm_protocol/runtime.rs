use super::*;
use kehto_firewall::{PermissionCategory, PermissionScope};
use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionLifetime, PermissionPrincipal, RuntimeAdapter,
    RuntimePermissions, ServiceDescriptor, ServiceRuntimeContext, SessionEntry, create_runtime,
};

fn session() -> SessionEntry {
    let hash = "a".repeat(64);
    let mut session = SessionEntry::new("a", "weather", &hash).with_domains(["cvm"]);
    session.permission_principal = Some(PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: hash,
    });
    session
}

#[test]
fn runtime_rechecks_the_lease_on_delayed_results_and_events() {
    let backend = Backend::default();
    let mut runtime = create_runtime(RuntimeAdapter::default());
    runtime.register_service("cvm", backend.service());
    let token = runtime.register_session(session());
    assert!(
        runtime
            .handle_bound_message(&token, &request(7, "wait"))
            .is_empty()
    );
    let execution = backend.log().started[0].1.clone();
    let notification = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
    assert!(execution.emit(notification.clone()));
    assert_eq!(
        runtime.drain_deliveries()[0].message["message"],
        notification
    );
    backend.log().allow = true;
    let results = runtime.poll();
    assert_eq!(results[0].message["id"], "r7");
    assert_eq!(results[0].message["message"]["id"], 7);
    runtime.register_session(session());
    assert!(!execution.emit(notification));
    assert!(
        runtime
            .handle_bound_message(&token, &request(8, "wait"))
            .is_empty()
    );
    assert_eq!(backend.log().closed.len(), 1);
}

struct Capture(Arc<Mutex<Option<ServiceRuntimeContext>>>);

impl ServiceHandler for Capture {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("cvm", "1.0.0")
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        *self.0.lock().unwrap() = Some(context);
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
}

#[test]
fn a_delayed_service_cannot_reuse_a_replaced_or_destroyed_registration() {
    let capture = Arc::new(Mutex::new(None));
    let mut runtime = create_runtime(RuntimeAdapter::default());
    runtime.register_service("cvm", Capture(capture.clone()));
    let backend = Backend::default();
    let mut service = backend.service();
    service.on_registered(capture.lock().unwrap().take().unwrap());
    assert!(handle(&mut service, "a", request(7, "wait")).is_empty());
    assert!(backend.log().started.is_empty());
    runtime.register_session(session());
    assert!(handle(&mut service, "a", request(7, "wait")).is_empty());
    runtime.register_session(session());
    assert!(handle(&mut service, "a", request(7, "wait")).is_empty());
    let previous = backend.log().started[0].1.clone();
    let current = backend.log().started[1].1.clone();
    assert_ne!(previous.session, current.session);
    assert_eq!(previous.check(), Err(CvmTransportError::SessionClosed));
    assert_eq!(current.check(), Ok(()));
    runtime.unregister_session("a");
    backend.log().allow = true;
    assert!(drain(&mut service).is_empty());
    assert_eq!(backend.log().closed.len(), 2);
}

#[test]
fn approvals_cover_the_exact_server_and_canonical_relay_set_before_contact() {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let calls = observed.clone();
    let policy = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |prompt| {
            let mut trace = calls.lock().unwrap();
            trace.push(prompt.clone());
            match trace.len() {
                1 => ApprovalAnswer::Deny(PermissionLifetime::Once),
                _ => ApprovalAnswer::Allow(PermissionLifetime::Session),
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = create_runtime(RuntimeAdapter {
        permissions: Some(policy),
        ..Default::default()
    });
    let capture = Arc::new(Mutex::new(None));
    runtime.register_service("cvm", Capture(capture.clone()));
    let token = runtime.register_session(session());
    assert!(runtime.is_current(&token));
    let backend = Backend::default();
    let mut service = backend.service();
    service.on_registered(capture.lock().unwrap().take().unwrap());
    let mut message = request(1, "wait");
    message["server"]["relays"] = json!(["wss://RELAY.example:443/", "wss://relay.example"]);
    assert_eq!(
        handle(&mut service, "a", message.clone())[0]["error"],
        "policy denied"
    );
    assert!(backend.log().started.is_empty());
    message["message"]["id"] = json!(2);
    let replies = handle(&mut service, "a", message);
    assert!(replies.is_empty(), "{replies:?}");
    let execution = backend.log().started[0].1.clone();
    assert_eq!(execution.check(), Ok(()));
    let prompted = observed.lock().unwrap()[0].clone();
    assert_eq!(prompted.missing.len(), 3);
    assert!(
        prompted
            .missing
            .iter()
            .any(|r| r.category == PermissionCategory::Network
                && r.scope == PermissionScope::origin("wss://relay.example"))
    );
    assert!(
        prompted
            .missing
            .iter()
            .any(|r| r.category == PermissionCategory::Resource
                && r.scope == PermissionScope::exact(format!("cvm:server:{KEY}")))
    );
    assert!(execution.emit(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})));
    runtime.with_permissions(|permissions| permissions.cancel_window("a"));
    assert_eq!(execution.check(), Err(CvmTransportError::PolicyDenied));
    backend.log().allow = true;
    let after_revocation = drain(&mut service);
    assert_eq!(after_revocation.len(), 1);
    assert_eq!(after_revocation[0].1["error"], "policy denied");
    let discovery =
        json!({"type":"cvm.discover","id":"lookup","query":{"relays":["wss://other.example"]}});
    assert_eq!(
        handle(&mut service, "a", discovery)[0]["servers"][0]["relays"],
        json!(["wss://other.example"])
    );
    assert_eq!(
        observed.lock().unwrap().last().unwrap().missing[0].operation,
        "cvm.discover"
    );
}
