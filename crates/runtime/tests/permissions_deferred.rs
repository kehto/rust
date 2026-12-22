//! Host-driven approval steps keep asynchronous UI work outside the permission lock.

use kehto_runtime::{
    AdmissionProgress, AdmissionTicket, ApprovalAnswer, ApprovalProgress, ApprovalPrompt,
    PermissionAdapter, PermissionAdmission, PermissionAdmissionRequest, PermissionAdmissionStatus,
    PermissionLifetime, PermissionPrincipal, PermissionRequirement, RuntimePermissions,
};

fn register(manager: &mut RuntimePermissions, window_id: &str) {
    let hash = "a".repeat(64);
    manager
        .register(
            window_id,
            PermissionPrincipal::Development {
                target: "http://localhost:5173".into(),
                artifact_hash: hash.clone(),
            },
            &hash,
        )
        .unwrap();
}

fn theme() -> PermissionAdmissionRequest {
    PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    }
}

fn prompt(progress: AdmissionProgress) -> (AdmissionTicket, ApprovalPrompt) {
    let AdmissionProgress::Prompt { ticket, prompt } = progress else {
        panic!("expected an admission prompt");
    };
    (ticket, prompt)
}

fn completed(progress: AdmissionProgress) -> PermissionAdmission {
    let AdmissionProgress::Complete(result) = progress else {
        panic!("expected a completed admission");
    };
    result
}

const SESSION: ApprovalAnswer = ApprovalAnswer::Allow(PermissionLifetime::Session);

#[test]
fn the_next_waiter_can_use_an_earlier_session_answer() {
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(|_| panic!("the host owns the event loop"))),
        ..Default::default()
    })
    .unwrap();
    register(&mut manager, "window");
    let (ticket, mut display) = prompt(manager.begin_admission("window", &theme()));
    assert_eq!(ticket.window_id(), "window");
    let AdmissionProgress::Waiting(waiter) = manager.begin_admission("window", &theme()) else {
        panic!("duplicate prompt");
    };
    display.missing.clear();
    let (ticket, fresh) = prompt(manager.poll_admission(ticket));
    assert_eq!(fresh.missing, [PermissionRequirement::interface("theme")]);
    let first = completed(manager.answer_admission(ticket, SESSION));
    let second = completed(manager.poll_admission(waiter));
    assert_eq!(manager.pending_count(), 0);
    assert_eq!(manager.grants().len(), 1);
    assert!(manager.is_admission_current("window", &first));
    assert!(manager.is_admission_current("window", &second));
}

#[test]
fn a_dropped_or_cancelled_ticket_releases_the_prompt_without_approving_anything() {
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        max_pending: 1,
        ..Default::default()
    })
    .unwrap();
    register(&mut manager, "window");
    let (ticket, display) = prompt(manager.begin_admission("window", &theme()));
    assert_eq!(
        completed(manager.begin_admission("window", &theme())).status,
        PermissionAdmissionStatus::Busy
    );
    drop(ticket);
    let (replacement, _) = prompt(manager.begin_admission("window", &theme()));
    assert!(display.signal.aborted());
    replacement.cancel();
    let cancelled = completed(manager.poll_admission(replacement));
    assert_eq!(cancelled.status, PermissionAdmissionStatus::Cancelled);
    assert!(manager.grants().is_empty());
}

#[test]
fn a_late_optional_answer_cannot_attach_to_a_replacement_document() {
    let mut manager = RuntimePermissions::new(PermissionAdapter::default()).unwrap();
    register(&mut manager, "window");
    let mut request = theme();
    request.optional = vec!["link".into()];
    request.available.push("link".into());
    let (ticket, _) = prompt(manager.begin_admission("window", &request));
    let (ticket, display) = prompt(manager.answer_admission(ticket, SESSION));
    assert_eq!(display.missing, [PermissionRequirement::interface("link")]);
    manager.rules_changed();
    register(&mut manager, "window");
    assert!(display.signal.aborted());
    assert!(manager.take_invalidations().is_empty());
    assert_eq!(
        completed(manager.answer_admission(ticket, SESSION)).status,
        PermissionAdmissionStatus::Cancelled
    );
    assert!(manager.grants().is_empty());
}

#[test]
fn a_selective_acl_downgrade_dismisses_one_sources_prompts_only() {
    let mut manager = RuntimePermissions::new(PermissionAdapter::default()).unwrap();
    register(&mut manager, "a");
    register(&mut manager, "b");
    let approved = manager
        .begin_approval(
            "a",
            "link.open",
            &[PermissionRequirement::interface("link")],
        )
        .unwrap();
    assert!(matches!(
        manager.poll_approval(&approved),
        Ok(ApprovalProgress::Prompt(_))
    ));
    let running = manager.answer_approval(&approved, SESSION).unwrap();
    let (first, display) = prompt(manager.begin_admission("a", &theme()));
    let (other, _) = prompt(manager.begin_admission("b", &theme()));
    manager.cancel_pending_for("a");
    assert!(display.signal.aborted());
    assert!(!running.aborted());
    assert_eq!(manager.pending_count(), 1);
    assert_eq!(
        completed(manager.answer_admission(first, SESSION)).status,
        PermissionAdmissionStatus::Cancelled
    );
    assert!(completed(manager.answer_admission(other, SESSION)).is_admitted());
    assert!(manager.has_interface("a", "link"));
}
