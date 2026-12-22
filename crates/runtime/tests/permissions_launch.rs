//! Deferred document launches bind the prompt, verified identity and eventual session.

use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, ApprovalProgress, ApprovalPrompt, DocumentAdmissionTicket,
    PermissionAdapter, PermissionAdmission, PermissionAdmissionRequest, PermissionAdmissionStatus,
    PermissionLifetime, PermissionRequirement, Runtime, RuntimeAdapter, RuntimePermissions,
    SessionEntry,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

type Progress = AdmissionProgress<DocumentAdmissionTicket>;

fn entry(window: &str) -> SessionEntry {
    SessionEntry::new(window, "feed", "a".repeat(64))
        .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)))
        .with_domains(["theme"])
}

fn setup(adapter: PermissionAdapter) -> Runtime {
    Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(adapter).unwrap()),
        ..Default::default()
    })
}

fn begin(runtime: &mut Runtime, entry: &SessionEntry) -> Option<Progress> {
    runtime.begin_document_admission(
        &entry.window_id,
        &entry.identity(),
        entry.permission_principal.clone().unwrap(),
        &PermissionAdmissionRequest {
            required: vec!["theme".into()],
            available: vec!["theme".into()],
            ..Default::default()
        },
    )
}

fn prompt(progress: Option<Progress>) -> (DocumentAdmissionTicket, ApprovalPrompt) {
    let Some(AdmissionProgress::Prompt { ticket, prompt }) = progress else {
        panic!("expected a deferred prompt")
    };
    (ticket, prompt)
}

fn complete(progress: Option<Progress>) -> PermissionAdmission {
    let Some(AdmissionProgress::Complete(result)) = progress else {
        panic!("expected a final decision")
    };
    result
}

const SESSION: ApprovalAnswer = ApprovalAnswer::Allow(PermissionLifetime::Session);

#[test]
fn the_acl_identity_and_launch_proof_must_agree_at_registration() {
    let mut runtime = setup(PermissionAdapter::default());
    let document = entry("a");
    let (ticket, display) = prompt(begin(&mut runtime, &document));
    assert_eq!(ticket.window_id(), document.window_id);
    assert!(!runtime.session_registry().is_registered("a"));
    assert_eq!(runtime.with_permissions(|p| p.pending_count()), Some(1));
    let (ticket, repeated) = prompt(runtime.poll_document_admission(ticket));
    assert_eq!(display.request, repeated.request);
    let admitted = complete(runtime.answer_document_admission(ticket, SESSION));
    assert!(admitted.is_admitted());
    let mut swapped = document.clone();
    swapped.d_tag = "another".into();
    assert!(
        runtime
            .register_admitted_session(swapped, &admitted)
            .is_none()
    );
    let token = runtime
        .register_admitted_session(document.clone(), &admitted)
        .unwrap();
    assert!(runtime.is_current(&token));
    assert!(begin(&mut runtime, &document).is_none());
    runtime.cancel_admission("a", &admitted);
    assert!(runtime.is_current(&token));
}

#[test]
fn blocked_sources_cannot_request_or_reuse_access_after_unblock() {
    let mut runtime = setup(PermissionAdapter::default());
    let document = entry("a");
    let sibling = entry("b");
    let (ticket, display) = prompt(begin(&mut runtime, &document));
    let (second, _) = prompt(begin(&mut runtime, &sibling));
    let admission = complete(runtime.answer_document_admission(second, SESSION));
    runtime.block(&document.identity());
    assert!(display.signal.aborted());
    assert!(runtime.answer_document_admission(ticket, SESSION).is_none());
    assert!(begin(&mut runtime, &document).is_none());
    runtime.unblock(&document.identity());
    assert!(
        runtime
            .register_admitted_session(sibling, &admission)
            .is_none()
    );
    assert_eq!(
        runtime.with_permissions(|p| p.principals().is_empty() && p.grants().is_empty()),
        Some(true)
    );
    let mut invalid = document;
    invalid.aggregate_hash = "b".repeat(64);
    assert!(begin(&mut runtime, &invalid).is_none());
}

#[test]
fn replacement_and_wrong_runtime_answers_are_harmless() {
    let mut runtime = setup(PermissionAdapter::default());
    let mut other = setup(PermissionAdapter::default());
    let document = entry("a");
    let (stale, display) = prompt(begin(&mut runtime, &document));
    let (current, _) = prompt(begin(&mut runtime, &document));
    assert!(display.signal.aborted());
    assert!(runtime.answer_document_admission(stale, SESSION).is_none());
    let (foreign, _) = prompt(begin(&mut other, &document));
    assert!(
        runtime
            .answer_document_admission(foreign, SESSION)
            .is_none()
    );
    assert_eq!(runtime.with_permissions(|p| p.pending_count()), Some(1));
    let admission = complete(runtime.answer_document_admission(current, SESSION));
    assert!(admission.is_admitted());
    runtime.cancel_admission("a", &admission);
    assert_eq!(runtime.with_permissions(|p| p.grants().len()), Some(0));
    let (last, prompt) = prompt(begin(&mut runtime, &document));
    runtime.destroy();
    assert!(prompt.signal.aborted());
    assert!(runtime.poll_document_admission(last).is_none());
    assert!(begin(&mut runtime, &document).is_none());
}

#[test]
fn abandoned_or_expired_startup_never_leaves_a_provisional_source() {
    let clock = Arc::new(AtomicU64::new(0));
    let now = clock.clone();
    let mut runtime = setup(PermissionAdapter {
        now: Box::new(move || now.load(Ordering::Acquire)),
        timeout_ms: 10,
        ..Default::default()
    });
    let (ticket, dropped) = prompt(begin(&mut runtime, &entry("a")));
    drop(ticket);
    let (late, timed_out) = prompt(begin(&mut runtime, &entry("b")));
    assert!(dropped.signal.aborted());
    clock.store(10, Ordering::Release);
    runtime.with_permissions(RuntimePermissions::expire_pending);
    assert!(timed_out.signal.aborted());
    assert!(runtime.answer_document_admission(late, SESSION).is_none());
    let (cancelled, _) = prompt(begin(&mut runtime, &entry("c")));
    cancelled.cancel();
    assert_eq!(
        complete(runtime.poll_document_admission(cancelled)).status,
        PermissionAdmissionStatus::Cancelled
    );
    assert_eq!(runtime.with_permissions(|p| p.principals().len()), Some(0));
}

#[test]
fn optional_interface_waits_for_an_equivalent_prompt_without_holding_a_lock() {
    let mut runtime = setup(PermissionAdapter::default());
    let document = entry("a").with_domains(["theme", "link"]);
    let (ticket, _) = prompt(runtime.begin_document_admission(
        "a",
        &document.identity(),
        document.permission_principal.clone().unwrap(),
        &PermissionAdmissionRequest {
            required: vec!["theme".into()],
            available: vec!["theme".into(), "link".into()],
            optional: vec!["link".into()],
            ..Default::default()
        },
    ));
    let earlier = runtime
        .with_permissions(|p| {
            let queued = p
                .begin_approval(
                    "a",
                    "link.open",
                    &[PermissionRequirement::interface("link")],
                )
                .unwrap();
            assert!(matches!(
                p.poll_approval(&queued),
                Ok(ApprovalProgress::Prompt(_))
            ));
            queued
        })
        .unwrap();
    let Some(AdmissionProgress::Waiting(waiter)) =
        runtime.answer_document_admission(ticket, SESSION)
    else {
        panic!("expected launch to wait for the earlier link prompt")
    };
    runtime
        .with_permissions(|p| p.answer_approval(&earlier, SESSION))
        .unwrap()
        .unwrap();
    let ready = complete(runtime.poll_document_admission(waiter));
    assert_eq!(ready.domains, ["theme", "link"]);
    let token = runtime.register_admitted_session(document, &ready).unwrap();
    assert!(runtime.is_current(&token));
}

#[test]
fn an_unrelated_queued_request_cannot_keep_an_expired_launch_alive() {
    let clock = Arc::new(AtomicU64::new(0));
    let now = clock.clone();
    let mut runtime = setup(PermissionAdapter {
        now: Box::new(move || now.load(Ordering::Acquire)),
        timeout_ms: 10,
        ..Default::default()
    });
    let (ticket, prompt) = prompt(begin(&mut runtime, &entry("reader")));
    clock.store(5, Ordering::Release);
    let sibling = runtime
        .with_permissions(|p| {
            p.begin_approval(
                "reader",
                "link.open",
                &[PermissionRequirement::interface("link")],
            )
        })
        .unwrap()
        .unwrap();
    clock.store(10, Ordering::Release);
    runtime.with_permissions(RuntimePermissions::expire_pending);
    assert!(prompt.signal.aborted());
    assert!(sibling.aborted());
    assert_eq!(runtime.with_permissions(|p| p.principals().len()), Some(0));
    assert!(runtime.answer_document_admission(ticket, SESSION).is_none());
}
