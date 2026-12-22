//! Exercise the same shared manager held by service workers using a real host thread.
use crate::{
    ApprovalFailure, PermissionAdapter, PermissionAdmissionRequest, PermissionRuleAction, Runtime,
    RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use serde_json::{Value, json};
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
    assert_eq!(
        runtime.try_handle_bound_message(&token, &query),
        Err(ApprovalFailure::Busy)
    );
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
        runtime.try_handle_bound_message(&token, &query).unwrap()[0].message["id"],
        "read"
    );
    runtime.destroy_bound_window(&token);
    assert!(!runtime.is_live(&token));
    assert_eq!(
        runtime.try_handle_bound_message(&token, &query),
        Ok(Vec::new())
    );
    assert_eq!(
        runtime.check_admission("reader", &principal, &proof),
        Ok(false)
    );
}

#[test]
fn mid_drain_contention_keeps_the_entire_batch_in_order_until_one_policy_check() {
    use crate::{ServiceDescriptor, ServiceHandler};
    use std::time::Duration;

    struct Provider(Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>);
    impl ServiceHandler for Provider {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("theme", "1")
        }
        fn handle_message(&mut self, _: &str, query: &Value, send: &mut dyn FnMut(Value)) {
            send(json!({"type":"theme.get.result","id":query["id"],"theme":{"colors":{}}}));
        }
        fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
            if let Some((start, held)) = self.0.take() {
                start.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(5)).unwrap();
                send(
                    "reader",
                    json!({"type":"theme.changed","theme":{"colors":{}}}),
                );
            }
        }
    }

    for revoke in [false, true] {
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
        let entry = SessionEntry::new("reader", "rss", "a".repeat(64))
            .with_domains(["theme"])
            .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)));
        let identity = entry.identity();
        let token = runtime.register_session(entry);
        let manager = runtime.permissions.clone().unwrap();
        let (start, when_started) = mpsc::channel();
        let (locked, held) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        runtime.register_service("theme", Provider(Some((start, held))));
        let worker = thread::spawn(move || {
            when_started.recv_timeout(Duration::from_secs(5)).unwrap();
            let _guard = manager.lock().unwrap();
            locked.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let query = json!({"type":"theme.get","id":"read"});
        assert!(runtime.handle_bound_message(&token, &query).is_empty());
        resume.send(()).unwrap();
        worker.join().unwrap();
        if revoke {
            runtime.revoke(&identity, "theme:read");
            runtime.grant(&identity, "theme:read");
            assert!(runtime.poll().is_empty());
        } else {
            let deliveries = runtime.poll();
            assert_eq!(deliveries.len(), 2);
            assert_eq!(deliveries[0].message["type"], "theme.get.result");
            assert_eq!(deliveries[1].message["type"], "theme.changed");
        }
        assert!(runtime.poll().is_empty());
    }
}

#[test]
fn contention_during_a_revocation_callback_cannot_lose_the_replacement_endpoint() {
    use crate::{ServiceDescriptor, ServiceHandler};
    use std::time::Duration;

    struct Observer(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl ServiceHandler for Observer {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("theme", "1")
        }

        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}

        fn on_permission_revoked(&mut self, window: &str) {
            assert_eq!(window, "reader");
            self.0.send(()).unwrap();
            self.1.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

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
    let entry = SessionEntry::new("reader", "rss", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)));
    let token = runtime.register_session(entry);
    let manager = runtime.permissions.clone().unwrap();
    let (begin, start) = mpsc::channel();
    let (locked, held) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    runtime.register_service("theme", Observer(begin, held));
    let context = runtime.contexts["theme"].clone();
    let stale = context.endpoint("reader").unwrap();
    let worker = thread::spawn(move || {
        start.recv_timeout(Duration::from_secs(5)).unwrap();
        let _guard = manager.lock().unwrap();
        locked.send(()).unwrap();
        release.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    assert_eq!(
        runtime.with_permissions(RuntimePermissions::clear),
        Some(true)
    );
    assert!(!stale.is_current());
    assert!(!runtime.is_current(&token));
    resume.send(()).unwrap();
    worker.join().unwrap();
    assert!(runtime.is_current(&token));
    let fresh = context
        .endpoint("reader")
        .expect("still registered after rule change");
    assert!(fresh.push(json!({"type":"theme.changed","theme":{"colors":{}}})));
    let replies = runtime.poll();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].token, token);
    assert_eq!(replies[0].message["type"], "theme.changed");
}
