//! Exercise the same shared manager held by service workers using a real host thread.
use crate::{
    ApprovalFailure, PermissionAdapter, PermissionAdmissionRequest, PermissionRuleAction, Runtime,
    RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use serde_json::json;
use std::{sync::mpsc, thread};

#[test]
fn temporary_contention_keeps_the_document_live_without_granting_authority() {
    let source = SessionEntry::new("reader", "rss", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)));
    let principal = source.permission_principal.clone().unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(
            RuntimePermissions::new(PermissionAdapter {
                default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
                ..Default::default()
            })
            .unwrap(),
        ),
        ..Default::default()
    });
    let req = PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    };
    let proof = runtime
        .prepare_admission_for("reader", &source.identity(), principal.clone(), &req)
        .unwrap();
    let token = runtime.register_admitted_session(source, &proof).unwrap();
    let authority = runtime.permissions.clone().unwrap();
    let (held, is_held) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let worker = thread::spawn(move || {
        let _guard = authority.lock().unwrap();
        held.send(()).unwrap();
        release.recv().unwrap();
    });
    is_held.recv().unwrap();
    assert!(runtime.is_live(&token));
    assert!(!runtime.is_current(&token));
    assert_eq!(
        runtime.check_admission("reader", &principal, &proof),
        Err(ApprovalFailure::Busy)
    );
    let query = json!({"type":"theme.get","id":"read"});
    assert!(runtime.handle_bound_message(&token, &query).is_empty());
    assert!(runtime.poll().is_empty());
    resume.send(()).unwrap();
    worker.join().unwrap();
    assert!(runtime.is_live(&token) && runtime.is_current(&token));
    assert_eq!(
        runtime.check_admission("reader", &principal, &proof),
        Ok(true)
    );
    assert_eq!(
        runtime.handle_bound_message(&token, &query)[0].message["id"],
        "read"
    );
    runtime.destroy_bound_window(&token);
    assert!(!runtime.is_live(&token));
    assert_eq!(
        runtime.check_admission("reader", &principal, &proof),
        Ok(false)
    );
}
