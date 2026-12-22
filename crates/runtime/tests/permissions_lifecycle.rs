//! Source-bound admissions, storage recovery, revocation and independent budgets.

use kehto_rate_limit::{
    RateLimitAction, RateLimitMode, RateLimitReason, create_rate_limiter,
    default_prompt_rate_limit_config, default_rate_limit_config,
};
use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, PermissionAdapter, PermissionAdmissionRequest,
    PermissionAdmissionStatus, PermissionLifetime, PermissionPersistence, PermissionPolicyOptions,
    PermissionPrincipal, PermissionRequirement, PermissionRuleAction, PermissionStorageFailure,
    RuntimePermissions,
};

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn verified() -> PermissionPrincipal {
    PermissionPrincipal::Verified {
        manifest_key: format!("nip5d:15129:{}", "b".repeat(64)),
        artifact_hash: "a".repeat(64),
    }
}

fn other() -> PermissionPrincipal {
    PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: "a".repeat(64),
    }
}

fn register(permissions: &mut RuntimePermissions, window_id: &str, principal: PermissionPrincipal) {
    permissions
        .register(window_id, principal, &"a".repeat(64))
        .unwrap();
}

fn theme() -> PermissionAdmissionRequest {
    PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    }
}

fn session() -> PermissionAdapter {
    PermissionAdapter {
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    }
}

#[derive(Default)]
struct File {
    text: Option<String>,
    fail_read: bool,
    fail_write: bool,
    reads: usize,
    writes: usize,
    errors: Vec<PermissionStorageFailure>,
}

#[derive(Default, Clone)]
struct Disk(Arc<Mutex<File>>);

impl PermissionPersistence for Disk {
    fn load(&mut self) -> Result<Option<String>, PermissionStorageFailure> {
        let mut file = self.0.lock().unwrap();
        file.reads += 1;
        if file.fail_read {
            return Err(PermissionStorageFailure::LoadFailed);
        }
        Ok(file.text.clone())
    }

    fn persist(&mut self, serialized: &str) -> Result<(), PermissionStorageFailure> {
        let mut file = self.0.lock().unwrap();
        file.writes += 1;
        if file.fail_write {
            return Err(PermissionStorageFailure::SaveFailed);
        }
        file.text = Some(serialized.to_owned());
        Ok(())
    }
}

impl Disk {
    fn host(&self) -> PermissionAdapter {
        let observed = self.clone();
        PermissionAdapter {
            persistence: Some(Box::new(self.clone())),
            on_storage_error: Some(Box::new(move |error| {
                observed.0.lock().unwrap().errors.push(error)
            })),
            prompt: Some(Box::new(|_| {
                ApprovalAnswer::Allow(PermissionLifetime::Persistent)
            })),
            ..Default::default()
        }
    }
}

#[test]
fn failed_reads_never_get_overwritten_by_retry() {
    for (initial, expected) in [
        (None, PermissionStorageFailure::LoadFailed),
        (Some("not json"), PermissionStorageFailure::InvalidState),
        (
            Some(r#"{"policies":{"app":"allow"}}"#),
            PermissionStorageFailure::UnsupportedVersion,
        ),
    ] {
        let disk = Disk::default();
        {
            let mut file = disk.0.lock().unwrap();
            file.text = initial.map(String::from);
            file.fail_read = initial.is_none();
        }
        let mut manager = RuntimePermissions::new(disk.host()).unwrap();
        register(&mut manager, "a", verified());
        assert!(!manager.available());
        assert!(!manager.retry_persistence());
        assert!(!manager.revoke("unknown-id"));
        assert_eq!(
            manager.admit("a", &theme()).status,
            PermissionAdmissionStatus::Unavailable
        );
        {
            let file = disk.0.lock().unwrap();
            assert_eq!(file.errors, [expected]);
            assert_eq!((file.reads, file.writes), (1, 0));
            assert_eq!(file.text.as_deref(), initial);
        }
        assert!(manager.clear());
        assert!(manager.available());
        assert!(manager.retry_persistence());
        assert_eq!(
            disk.0.lock().unwrap().text.as_deref(),
            Some(r#"{"version":1,"grants":[]}"#)
        );
    }
}

#[test]
fn only_successful_writes_can_publish_durable_decisions() {
    let disk = Disk::default();
    disk.0.lock().unwrap().fail_write = true;
    let mut manager = RuntimePermissions::new(disk.host()).unwrap();
    register(&mut manager, "a", verified());
    assert_eq!(
        manager.admit("a", &theme()).status,
        PermissionAdmissionStatus::Unavailable
    );
    assert!(manager.grants().is_empty());
    assert!(manager.available());
    assert_eq!(
        disk.0.lock().unwrap().errors,
        [PermissionStorageFailure::SaveFailed]
    );
    disk.0.lock().unwrap().fail_write = false;
    assert!(manager.admit("a", &theme()).is_admitted());
    assert_eq!(manager.grants().len(), 1);
    manager.retire("a");
    let mut host = disk.host();
    host.prompt = None;
    let mut restored = RuntimePermissions::new(host).unwrap();
    register(&mut restored, "a", verified());
    assert!(restored.admit("a", &theme()).is_admitted());
    assert_eq!(disk.0.lock().unwrap().writes, 2);
    register(&mut restored, "a", other());
    assert!(!restored.has_interface("a", "theme"));
}

#[test]
fn revoke_cancels_same_principal_siblings_and_recovers_without_reloading() {
    let disk = Disk::default();
    let mut manager = RuntimePermissions::new(disk.host()).unwrap();
    register(&mut manager, "window", verified());
    register(&mut manager, "sibling", verified());
    register(&mut manager, "elsewhere", other());
    let first = manager.admit("window", &theme());
    let sibling = manager.admit("sibling", &theme());
    let requirements = [PermissionRequirement::interface("theme")];
    let running = manager
        .authorize("sibling", "theme.get", &requirements)
        .unwrap();
    let pending = manager
        .begin_approval("window", "theme.get", &requirements)
        .unwrap();
    let observed = Arc::new(AtomicUsize::new(0));
    let calls = observed.clone();
    let subscription = manager.subscribe_invalidation(move || {
        calls.fetch_add(1, Ordering::Relaxed);
    });
    let grant = manager.grants()[0].id.clone();
    disk.0.lock().unwrap().fail_write = true;
    assert!(!manager.revoke(&grant));
    assert!(running.aborted() && pending.aborted());
    assert!(manager.owns_admission("window", &verified(), &first));
    assert!(!manager.is_admission_for("window", &verified(), &first));
    assert!(!manager.is_admission_current("sibling", &sibling));
    assert_eq!(manager.take_invalidations(), ["sibling", "window"]);
    assert_eq!(observed.load(Ordering::Relaxed), 1);
    assert!(manager.unsubscribe_invalidation(subscription));
    assert!(!manager.unsubscribe_invalidation(subscription));
    assert!(!manager.retry_persistence());
    assert!(!manager.available());
    assert!(manager.grants().is_empty());
    disk.0.lock().unwrap().fail_write = false;
    assert!(manager.retry_persistence());
    assert_eq!(disk.0.lock().unwrap().reads, 1);
    assert!(manager.available());
    assert!(!manager.is_admission_for("window", &verified(), &first));
    assert!(manager.admit("window", &theme()).is_admitted());
    assert!(manager.clear());
    assert_eq!(observed.load(Ordering::Relaxed), 1);
    assert_eq!(
        manager.take_invalidations(),
        ["elsewhere", "sibling", "window"]
    );
}

#[test]
fn issued_proofs_survive_cloning_but_reject_tampering_and_source_replacement() {
    let mut manager = RuntimePermissions::new(session()).unwrap();
    register(&mut manager, "one", verified());
    register(&mut manager, "two", verified());
    assert_eq!(manager.principals(), [&verified(), &verified()]);
    let admission = manager.admit("one", &theme());
    assert!(manager.is_admission_for("one", &verified(), &admission.clone()));
    assert!(!manager.is_admission_for("one", &other(), &admission));
    assert!(!manager.is_admission_current("two", &admission));
    let mut tampered = admission.clone();
    tampered.domains.push("shell".into());
    assert!(!manager.is_admission_current("one", &tampered));
    let empty = manager.admit("two", &PermissionAdmissionRequest::default());
    assert!(manager.is_admission_current("two", &empty));
    let denied = manager.admit("missing", &theme());
    assert!(!manager.owns_admission("one", &verified(), &denied));
    assert!(!manager.has_interface("missing", "theme"));
    assert!(manager.clear());
    assert!(!manager.is_admission_current("two", &empty));
    assert!(manager.owns_admission("one", &verified(), &admission));
    register(&mut manager, "one", verified());
    assert!(!manager.owns_admission("one", &verified(), &admission));
    assert!(!manager.is_admission_current("one", &admission));
    manager.retire("two");
    assert!(!manager.is_admission_current("two", &empty));
    assert_eq!(manager.principals(), [&verified()]);
    assert!(!manager.has_interface("one", "theme"));
}

#[test]
fn startup_limits_apply_before_deduplication_or_prompting() {
    let mut manager = RuntimePermissions::new(session()).unwrap();
    register(&mut manager, "one", verified());
    let too_many = PermissionAdmissionRequest {
        required: vec!["theme".into(); 129],
        ..theme()
    };
    let too_much_launch = PermissionAdmissionRequest {
        launch_requirements: vec![PermissionRequirement::interface("theme"); 129],
        ..theme()
    };
    for request in [too_many, too_much_launch] {
        assert_eq!(
            manager.admit("one", &request).status,
            PermissionAdmissionStatus::Denied
        );
    }
    assert!(manager.grants().is_empty());
}

#[test]
fn rule_changes_recheck_admission_even_when_there_was_no_stored_grant() {
    let enabled = Arc::new(AtomicBool::new(true));
    let policy = enabled.clone();
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(move |_, _| {
            if policy.load(Ordering::Relaxed) {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Deny
            }
        })),
        ..Default::default()
    })
    .unwrap();
    register(&mut manager, "one", verified());
    let original = manager.admit("one", &theme());
    assert!(manager.grants().is_empty());
    manager.rules_changed();
    assert!(manager.is_admission_current("one", &original));
    enabled.store(false, Ordering::Relaxed);
    manager.rules_changed();
    assert!(!manager.is_admission_current("one", &original));
}

#[test]
fn eviction_applies_to_the_next_operation_without_revoking_current_work() {
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        policy: PermissionPolicyOptions {
            max_grants: Some(1),
            ..Default::default()
        },
        ..session()
    })
    .unwrap();
    register(&mut manager, "one", verified());
    let signal = manager
        .authorize(
            "one",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
        .unwrap();
    manager
        .authorize(
            "one",
            "link.open",
            &[PermissionRequirement::interface("link")],
        )
        .unwrap();
    assert!(!signal.aborted());
    assert!(!manager.has_interface("one", "theme"));
    assert!(manager.has_interface("one", "link"));
    let id = manager.grants()[0].id.clone();
    manager.revoke(&id);
    assert!(signal.aborted());
}

#[test]
fn prompt_and_operation_budgets_are_independent_and_observe_mode_cannot_open_an_interface() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = events.clone();
    let now = Arc::new(AtomicU64::default());
    let clock = now.clone();
    let mut operations = default_rate_limit_config();
    operations.capacity = 4.0;
    operations.action = RateLimitAction::Block;
    operations.unfocused_multiplier = 0.25;
    let mut prompts = default_prompt_rate_limit_config();
    prompts.capacity = 1.0;
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        now: Box::new(move || clock.load(Ordering::Relaxed)),
        rate_limiter: Some(Box::new(create_rate_limiter(operations).unwrap())),
        prompt_rate_limiter: Some(Box::new(create_rate_limiter(prompts).unwrap())),
        on_rate_limit: Some(Box::new(move |event| captured.lock().unwrap().push(event))),
        ..session()
    })
    .unwrap();
    register(&mut manager, "one", verified());
    manager.set_focused("one", false);
    assert!(manager.admit("one", &theme()).is_admitted());
    let scopes = [PermissionRequirement::interface("theme")];
    assert!(manager.authorize("one", "theme.get", &scopes).is_ok());
    assert_eq!(
        manager.authorize("one", "theme.get", &scopes).unwrap_err(),
        ApprovalFailure::Busy
    );
    assert!(
        manager
            .charge("one", "theme.get", RateLimitMode::Observe)
            .is_ok()
    );
    let link = [PermissionRequirement::interface("link")];
    assert_eq!(
        manager.authorize("one", "link.open", &link).unwrap_err(),
        ApprovalFailure::Busy
    );
    assert!(!manager.has_interface("one", "link"));
    let entries = events.lock().unwrap().clone();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].reason, RateLimitReason::RateExceeded);
    assert_eq!(entries[0].action, RateLimitAction::Block);
    assert_eq!(entries[1].action, RateLimitAction::Flag);
    assert_eq!(entries[2].operation, "permission.prompt");
    assert_eq!(entries[2].window_id, "one");
    now.store(61_000, Ordering::Relaxed);
    assert!(manager.authorize("one", "link.open", &link).is_ok());
    manager.retire("one");
    assert_eq!(
        manager.charge("one", "theme.get", RateLimitMode::Observe),
        Err(ApprovalFailure::Unavailable)
    );
}

#[test]
fn an_ongoing_host_check_can_cancel_immediately_before_execution() {
    let allowed = Arc::new(AtomicBool::new(true));
    let gate = allowed.clone();
    let flag = allowed.clone();
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        allowed: Some(Box::new(move |_, _, _| gate.load(Ordering::Relaxed))),
        default_decision: Some(Box::new(move |_, _| {
            flag.store(false, Ordering::Relaxed);
            PermissionRuleAction::Allow
        })),
        ..Default::default()
    })
    .unwrap();
    register(&mut manager, "one", verified());
    let ticket = manager
        .begin_approval(
            "one",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
        .unwrap();
    assert!(matches!(
        manager.poll_approval(&ticket),
        Err(ApprovalFailure::Cancelled)
    ));
    allowed.store(true, Ordering::Relaxed);
    let unknown = manager
        .begin_approval(
            "one",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
        .unwrap();
    let mut second = RuntimePermissions::new(session()).unwrap();
    register(&mut second, "one", verified());
    assert!(matches!(
        second.poll_approval(&unknown),
        Err(ApprovalFailure::Cancelled)
    ));
    assert!(matches!(
        manager.poll_approval(&unknown),
        Err(ApprovalFailure::Cancelled)
    ));
}
