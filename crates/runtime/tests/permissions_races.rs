//! Request token failures, late cancellations and retirement races.

use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, ApprovalProgress, ApprovalSignal, PermissionAdapter,
    PermissionLifetime, PermissionPrincipal, PermissionRequirement, PermissionRuleAction,
    RuntimePermissions,
};
use std::sync::{Arc, Mutex};

fn manager(adapter: PermissionAdapter, development: bool) -> RuntimePermissions {
    let mut permissions = RuntimePermissions::new(adapter).unwrap();
    let hash = "a".repeat(64);
    let principal = if development {
        PermissionPrincipal::Development {
            target: "http://localhost:5173".into(),
            artifact_hash: hash.clone(),
        }
    } else {
        PermissionPrincipal::Verified {
            manifest_key: format!("nip5d:15129:{}", "b".repeat(64)),
            artifact_hash: hash.clone(),
        }
    };
    permissions.register("a", principal.clone(), &hash).unwrap();
    permissions.register("b", principal, &hash).unwrap();
    permissions
}

fn theme() -> PermissionRequirement {
    PermissionRequirement::interface("theme")
}

#[test]
fn entropy_failure_and_duplicate_tokens_never_replace_a_pending_or_committed_decision() {
    let mut entropy = std::iter::once(None).chain(std::iter::repeat(Some([5u8; 16])));
    let mut permissions = manager(
        PermissionAdapter {
            random_id: Box::new(move || entropy.next().flatten()),
            ..Default::default()
        },
        false,
    );
    assert_eq!(
        permissions
            .begin_approval("a", "theme.get", &[theme()])
            .unwrap_err(),
        ApprovalFailure::Unavailable
    );
    let first = permissions
        .begin_approval("a", "theme.get", &[theme()])
        .unwrap();
    assert_eq!(
        permissions
            .begin_approval("b", "theme.get", &[theme()])
            .unwrap_err(),
        ApprovalFailure::Unavailable
    );
    assert!(matches!(
        permissions.poll_approval(&first),
        Ok(ApprovalProgress::Prompt(_))
    ));
    permissions
        .answer_approval(&first, ApprovalAnswer::Allow(PermissionLifetime::Session))
        .unwrap();
    assert_eq!(
        permissions
            .begin_approval("b", "theme.get", &[theme()])
            .unwrap_err(),
        ApprovalFailure::Unavailable
    );
    assert!(permissions.has_interface("a", "theme"));
    assert!(!permissions.has_interface("b", "theme"));
}

#[test]
fn a_cancellation_during_final_authorization_cannot_install_the_answer() {
    let watched: Arc<Mutex<Option<ApprovalSignal>>> = Arc::default();
    let state = watched.clone();
    let mut permissions = manager(
        PermissionAdapter {
            default_decision: Some(Box::new(move |_, _| {
                if let Some(signal) = &*state.lock().unwrap() {
                    signal.cancel();
                }
                PermissionRuleAction::Ask
            })),
            ..Default::default()
        },
        false,
    );
    let ticket = permissions
        .begin_approval("a", "theme.get", &[theme()])
        .unwrap();
    let ApprovalProgress::Prompt(ui) = permissions.poll_approval(&ticket).unwrap() else {
        panic!("host expected a prompt");
    };
    *watched.lock().unwrap() = Some(ui.signal);
    assert_eq!(
        permissions
            .answer_approval(&ticket, ApprovalAnswer::Allow(PermissionLifetime::Session))
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert!(permissions.grants().is_empty());
}

#[test]
fn cancelling_one_window_preserves_a_sibling_and_is_idempotent_for_unknown_windows() {
    let mut permissions = manager(PermissionAdapter::default(), false);
    let a = permissions
        .begin_approval("a", "theme.get", &[theme()])
        .unwrap();
    let b = permissions
        .begin_approval("b", "theme.get", &[theme()])
        .unwrap();
    permissions.cancel_window("unknown");
    assert_eq!(permissions.pending_count(), 2);
    permissions.cancel_window("a");
    assert!(a.aborted());
    assert!(!b.aborted());
    assert_eq!(permissions.pending_count(), 1);
    permissions.cancel_pending();
    assert!(b.aborted());
    assert_eq!(permissions.pending_count(), 0);
}

#[test]
fn persistent_denial_requires_verified_identity_and_a_successful_durable_write() {
    for development in [true, false] {
        let mut permissions = manager(
            PermissionAdapter {
                prompt: Some(Box::new(|_| {
                    ApprovalAnswer::Deny(PermissionLifetime::Persistent)
                })),
                ..Default::default()
            },
            development,
        );
        assert_eq!(
            permissions
                .authorize("a", "theme.get", &[theme()])
                .unwrap_err(),
            ApprovalFailure::Unavailable
        );
        assert!(permissions.grants().is_empty());
    }
}
