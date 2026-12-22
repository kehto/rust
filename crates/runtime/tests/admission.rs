//! Runtime integration of the host approval manager with document lifetimes.

use kehto_rate_limit::{RateLimitAction, RateLimitError, RateLimitReason};
use kehto_runtime::*;
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

fn source() -> SessionEntry {
    SessionEntry::new("tab", "feed", "b".repeat(64))
        .with_domains(["theme", "shell", "storage"])
        .with_manifest_key(format!("nip5d:35129:{}:feed", "c".repeat(64)))
}

fn request() -> PermissionAdmissionRequest {
    PermissionAdmissionRequest {
        available: vec!["theme".into(), "storage".into()],
        required: vec!["theme".into(), "storage".into()],
        ..Default::default()
    }
}

fn scoped(adapter: PermissionAdapter) -> Runtime {
    Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(adapter).unwrap()),
        ..Default::default()
    })
}

fn allow() -> PermissionAdapter {
    PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        ..Default::default()
    }
}

fn admit(rt: &mut Runtime, entry: &SessionEntry) -> Option<PermissionAdmission> {
    rt.prepare_admission_for(
        &entry.window_id,
        &entry.identity(),
        entry.permission_principal.clone().unwrap(),
        &request(),
    )
}

#[derive(Clone, Default)]
struct Fixture(Arc<Mutex<Option<ServiceRuntimeContext>>>);

impl Fixture {
    fn context(&self) -> ServiceRuntimeContext {
        self.0.lock().unwrap().clone().unwrap()
    }
}

impl ServiceHandler for Fixture {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("probe", "1")
    }
    fn on_registered(&mut self, c: ServiceRuntimeContext) {
        *self.0.lock().unwrap() = Some(c);
    }
    fn message_capabilities(&self) -> MessageCapabilities {
        MessageCapabilities::from([("probe.open".into(), None)])
    }
    fn on_permission_denied(
        &mut self,
        _: &str,
        m: &Value,
        reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        send(json!({"type":"probe.denied","id":m["id"],"error":reason}));
    }
    fn handle_message(&mut self, _: &str, m: &Value, send: &mut dyn FnMut(Value)) {
        send(json!({"type":"probe.opened","id":m["id"]}));
    }
}

#[test]
fn the_admitted_document_is_pinned_before_prompt_and_cannot_rotate_its_grants() {
    let source = source();
    let mut runtime = scoped(PermissionAdapter {
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    });
    let service = Fixture::default();
    runtime.register_service("theme", service.clone());
    assert!(runtime.has_permissions());
    let first = admit(&mut runtime, &source).unwrap();
    assert!(first.is_admitted());
    assert!(service.context().endpoint("tab").is_none());
    let second = admit(&mut runtime, &source).unwrap();
    runtime.cancel_admission("tab", &first);
    assert!(
        runtime
            .register_admitted_session(source.clone(), &first)
            .is_none()
    );
    runtime.cancel_admission("tab", &second);
    assert!(
        runtime
            .register_admitted_session(source.clone(), &second)
            .is_none()
    );
    let interrupted = admit(&mut runtime, &source).unwrap();
    runtime.block(&source.identity());
    assert!(admit(&mut runtime, &source).is_none());
    runtime.unblock(&source.identity());
    assert!(
        runtime
            .register_admitted_session(source.clone(), &interrupted)
            .is_none()
    );
    let proof = admit(&mut runtime, &source).unwrap();
    let mut tampered = source.clone();
    tampered.d_tag = "other".into();
    assert!(
        runtime
            .register_admitted_session(tampered, &proof)
            .is_none()
    );
    let expanded = source
        .clone()
        .with_domains(["theme", "storage", "relay", "shell"]);
    assert!(
        runtime
            .register_admitted_session(expanded, &proof)
            .is_none()
    );
    let token = runtime
        .register_admitted_session(source.clone(), &proof)
        .unwrap();
    assert!(runtime.is_current(&token));
    assert!(admit(&mut runtime, &source).is_none());
    let context = service.context();
    let endpoint = context.endpoint("tab").unwrap();
    let retention = context
        .authorize_with_signal(
            "tab",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
        .unwrap();
    assert!(!retention.aborted());
    runtime.revoke(&source.identity(), "relay:read");
    assert!(!retention.aborted());
    assert!(endpoint.is_current());
    assert!(
        runtime
            .with_permissions(|permissions| {
                let grant = permissions.grants()[0].id.clone();
                permissions.revoke(&grant)
            })
            .unwrap()
    );
    assert!(retention.aborted());
    assert!(!endpoint.is_current());
    assert!(!runtime.is_current(&token));
    assert!(runtime.destroy_bound_window(&token));
}

#[test]
fn admission_requires_its_original_manager_principal_and_explicit_namespace() {
    let source = source();
    let mut issuer = scoped(allow());
    let proof = admit(&mut issuer, &source).unwrap();
    assert!(proof.is_admitted());

    let mut unscoped = Runtime::default();
    assert!(admit(&mut unscoped, &source).is_none());
    assert_eq!(
        unscoped.check_admission("tab", source.permission_principal.as_ref().unwrap(), &proof),
        Err(ApprovalFailure::Unavailable)
    );
    assert!(
        unscoped
            .register_admitted_session(source.clone(), &proof)
            .is_none()
    );
    assert!(unscoped.with_permissions(|_| ()).is_none());

    let mut incomplete = source.clone();
    incomplete.permission_principal = None;
    assert!(
        issuer
            .register_admitted_session(incomplete, &proof)
            .is_none()
    );
    let mut implicit = source.clone();
    implicit.domains = None;
    assert!(issuer.register_admitted_session(implicit, &proof).is_none());
    assert!(!issuer.session_registry().is_registered("tab"));
    let token = issuer.register_admitted_session(source, &proof).unwrap();
    assert!(issuer.is_current(&token));
}

#[test]
fn a_rejected_or_unverified_registration_cannot_use_an_earlier_session() {
    let mut runtime = scoped(PermissionAdapter::default());
    let good = source();
    assert!(!admit(&mut runtime, &good).unwrap().is_admitted());
    let token = runtime.register_session(good.clone());
    assert!(runtime.is_current(&token));
    assert!(
        runtime
            .handle_bound_message(&token, &json!({"type":"theme.get","id":"a"}))
            .is_empty()
    );
    let blank = runtime.register_session(SessionEntry::new("tab", "feed", "hash"));
    assert!(!runtime.is_current(&token));
    assert!(!runtime.is_current(&blank));
    let mut mismatch = good.clone();
    mismatch.aggregate_hash = "c".repeat(64);
    assert!(admit(&mut runtime, &mismatch).is_none());
    let wrong = runtime.register_session(mismatch);
    assert!(!runtime.is_current(&wrong));
    runtime.destroy();
    assert!(admit(&mut runtime, &good).is_none());
}

#[test]
fn local_development_storage_never_aliases_the_published_artifact() {
    let mut runtime = scoped(allow());
    let mut local = source();
    local.permission_principal = Some(PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: local.aggregate_hash.clone(),
    });
    let admission = admit(&mut runtime, &local).unwrap();
    let token = runtime
        .register_admitted_session(local, &admission)
        .unwrap();
    let set = json!({"type":"storage.set","id":"write","key":"pref","value":"local"});
    let get = json!({"type":"storage.get","id":"read","key":"pref"});
    assert_eq!(
        runtime.handle_bound_message(&token, &set)[0].message["ok"],
        true
    );
    assert_eq!(
        runtime.handle_bound_message(&token, &get)[0].message["value"],
        "local"
    );
    let published = runtime.register_session(source());
    assert!(!runtime.is_current(&token));
    assert_eq!(
        runtime.handle_bound_message(&published, &get)[0].message,
        json!({"type":"storage.get.result","id":"read","value":null})
    );
}

#[test]
fn replacing_a_policy_source_cannot_transfer_an_existing_transport_or_service_lease() {
    let mut runtime = scoped(allow());
    let service = Fixture::default();
    runtime.register_service("theme", service.clone());
    let original = source();
    let second = SessionEntry::new("other", "reader", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:15129:{}", "f".repeat(64)));
    let unrelated = runtime.register_session(second.clone());
    for replacement in [Some(second), Some(original.clone()), None] {
        let token = runtime.register_session(original.clone());
        let endpoint = service.context().endpoint("tab").unwrap();
        runtime
            .with_permissions(|manager| {
                manager.retire("tab");
                if let Some(replacement) = replacement {
                    manager
                        .register(
                            "tab",
                            replacement.permission_principal.unwrap(),
                            &replacement.aggregate_hash,
                        )
                        .unwrap();
                }
            })
            .unwrap();
        assert!(!runtime.is_live(&token));
        assert!(!endpoint.is_current());
        assert!(runtime.is_current(&unrelated));
        assert!(
            runtime
                .handle_bound_message(&token, &json!({"type":"theme.get","id":"read"}))
                .is_empty()
        );
    }
}

#[test]
fn policy_extensions_have_bounded_replay_and_delegate_admission_failures_to_the_owner() {
    let mut runtime = scoped(allow());
    let entry = source().with_domains(["probe"]);
    runtime.register_session(entry.clone());
    runtime.register_service("probe", Fixture::default());
    for id in [json!(""), json!(1), json!("€".repeat(257))] {
        assert!(
            runtime
                .handle_message("tab", &json!({"type":"probe.open","id":id}))
                .is_empty()
        );
    }
    let too_large = json!({"type":"probe.open","id":"open","data":vec![true;8192]});
    assert!(runtime.handle_message("tab", &too_large).is_empty());
    let req = json!({"type":"probe.open","id":"open"});
    let ok = json!({"type":"probe.opened","id":"open"});
    assert_eq!(runtime.handle_message("tab", &req)[0].message, ok);
    assert!(runtime.handle_message("tab", &req).is_empty());
    runtime.register_session(entry.clone());
    assert_eq!(runtime.handle_message("tab", &req)[0].message, ok);
    let mut denied = scoped(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Deny)),
        ..Default::default()
    });
    denied.register_session(entry);
    denied.register_service("probe", Fixture::default());
    assert_eq!(
        denied.handle_message("tab", &req)[0].message,
        json!({"type":"probe.denied","id":"open","error":"denied"})
    );
}

#[test]
fn a_busy_or_poisoned_policy_cannot_grant_privileges_or_block_cleanup() {
    let mut runtime = scoped(allow());
    let service = Fixture::default();
    runtime.register_service("theme", service.clone());
    let token = runtime.register_session(source());
    let context = service.context();
    let query = || {
        context.authorize_operation(
            "tab",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
    };
    assert!(context.max_permission_requirements().unwrap() > 0);
    runtime
        .with_permissions(|_| {
            assert_eq!(context.max_permission_requirements(), Some(0));
            assert_eq!(query(), Err(ApprovalFailure::Busy));
        })
        .unwrap();
    assert!(query().is_ok());
    let failed = catch_unwind(AssertUnwindSafe(|| {
        runtime.with_permissions(|_| panic!("host policy update interrupted"));
    }));
    assert!(failed.is_err());
    assert!(!runtime.is_current(&token));
    assert_eq!(query(), Err(ApprovalFailure::Unavailable));
    assert!(runtime.poll().is_empty());
    assert!(
        runtime
            .handle_bound_message(&token, &json!({"type":"theme.get","id":"read"}))
            .is_empty()
    );
    assert!(runtime.with_permissions(|_| ()).is_none());
    let another = SessionEntry {
        window_id: "second".into(),
        ..source()
    };
    assert!(admit(&mut runtime, &another).is_none());
    let replacement = runtime.register_session(source());
    assert!(!runtime.is_current(&replacement));
}

struct Budget;
impl TemporalPolicy for Budget {
    fn evaluate(
        &mut self,
        o: &TemporalObservation,
        mode: RateLimitMode,
    ) -> Result<TemporalDecision, RateLimitError> {
        if o.operation == "storage.set" {
            return Err(RateLimitError::InvalidConfig);
        }
        if o.operation == "inc.channel.list" {
            assert_eq!(mode, RateLimitMode::Observe);
        }
        assert_ne!(o.operation, "config.unsubscribe");
        Ok(TemporalDecision {
            allowed: mode == RateLimitMode::Observe,
            action: RateLimitAction::Block,
            reason: RateLimitReason::RateExceeded,
        })
    }
    fn retire(&mut self, _: &str, _: &str) {}
}

#[test]
fn data_access_enforces_budgets_but_cleanup_and_channel_lists_remain_available() {
    let mut runtime = scoped(PermissionAdapter {
        rate_limiter: Some(Box::new(Budget)),
        ..allow()
    });
    let entry = source().with_domains(["theme", "storage", "inc", "config"]);
    runtime.register_session(entry.clone());
    let get = json!({"type":"storage.get","id":"one","key":"pref"});
    let set = json!({"type":"storage.set","id":"two","key":"pref","value":"dark"});
    let list = json!({"type":"inc.channel.list","id":"channels"});
    assert_eq!(
        runtime.handle_message("tab", &get)[0].message["error"],
        "rate limit exceeded"
    );
    assert_eq!(
        runtime.handle_message("tab", &set)[0].message["error"],
        "permission budget unavailable"
    );
    assert_eq!(
        runtime.handle_message("tab", &list)[0].message["channels"],
        json!([])
    );
    assert!(
        runtime
            .handle_message("tab", &json!({"type":"config.unsubscribe"}))
            .is_empty()
    );
    let theme = json!({"type":"theme.get","id":"theme"});
    assert_eq!(
        runtime.handle_message("tab", &theme)[0].message["type"],
        "theme.get.result"
    );
    runtime.block(&entry.identity());
    runtime.unblock(&entry.identity());
    runtime
        .with_permissions(|policy| assert!(policy.clear()))
        .unwrap();
    assert_eq!(
        runtime.handle_message("tab", &theme)[0].message["type"],
        "theme.get.result"
    );
}

#[test]
fn an_extension_notice_without_an_id_is_not_treated_as_a_replayed_call() {
    let mut runtime = scoped(allow());
    runtime.register_session(source().with_domains(["probe"]));
    runtime.register_service("probe", Fixture::default());
    for _ in 0..2 {
        assert_eq!(
            runtime.handle_message("tab", &json!({"type":"probe.open"}))[0].message["type"],
            "probe.opened"
        );
    }
}

#[test]
fn scoped_inc_recipient_checks_and_queued_close_messages_follow_the_registration() {
    let source = source().with_domains(["inc"]);
    let target = SessionEntry::new("other", "reader", "a".repeat(64))
        .with_domains(["inc"])
        .with_manifest_key(format!("nip5d:15129:{}", "f".repeat(64)));
    let mut runtime = scoped(allow());
    let sender = runtime.register_session(source.clone());
    let recipient = runtime.register_session(target.clone());
    let address = runtime.get_inc_endpoint_id("other").unwrap();
    let open = json!({"type":"inc.channel.open","id":"connect","target":address});
    let result = runtime.handle_bound_message(&sender, &open);
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].token, recipient);
    runtime.revoke(&target.identity(), "relay:read");
    runtime.destroy_bound_window(&recipient);
    runtime.register_session(target);
    let terminal = runtime.poll();
    assert_eq!(terminal.len(), 1);
    assert_eq!(terminal[0].token, sender);
    assert_eq!(terminal[0].message["type"], "inc.channel.closed");
}
