//! Exercise the web approval coordinator's abort event across native workers.

use kehto_runtime::{
    ApprovalAnswer, ApprovalCancellation, ApprovalFailure, ApprovalListener, ApprovalProgress,
    ApprovalSignal, PermissionAdapter, PermissionLifetime, PermissionPrincipal,
    PermissionRequirement, RuntimePermissions,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Barrier};
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(10);

fn register(manager: &mut RuntimePermissions, window_id: &str) {
    let hash = "a".repeat(64);
    let source = PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: hash.clone(),
    };
    manager.register(window_id, source, &hash).unwrap();
}

fn manager() -> RuntimePermissions {
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    register(&mut manager, "reader");
    register(&mut manager, "other");
    manager
}

fn theme(manager: &mut RuntimePermissions, window_id: &str) -> ApprovalSignal {
    manager
        .authorize(
            window_id,
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
        .unwrap()
}

fn notified_once(listener: &ApprovalListener) {
    assert_eq!(listener.wait_timeout(DEADLINE), Ok(()));
    assert_eq!(listener.try_wait(), Err(TryRecvError::Disconnected));
}

#[test]
fn listening_before_during_and_after_abort_delivers_only_once() {
    let cancellation = ApprovalCancellation::default();
    let reader = cancellation.signal.clone();
    let early = reader.listen();
    let sibling = cancellation.signal.listen();
    assert_eq!(early.try_wait(), Err(TryRecvError::Empty));
    assert_eq!(
        early.wait_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    let worker = std::thread::spawn(move || sibling.wait_timeout(DEADLINE));
    cancellation.abort();
    cancellation.abort();
    reader.cancel();
    assert!(reader.aborted());
    assert_eq!(worker.join().unwrap(), Ok(()));
    notified_once(&early);
    let late = reader.listen();
    assert_eq!(late.try_wait(), Ok(()));
    assert_eq!(late.try_wait(), Err(TryRecvError::Disconnected));
    assert_eq!(reader.listen().wait(), Ok(()));
}

#[test]
fn listeners_do_not_retain_dropped_sources_or_cancel_live_work() {
    let removed = ApprovalSignal::default().listen();
    assert_eq!(
        removed.wait_timeout(DEADLINE),
        Err(RecvTimeoutError::Disconnected)
    );
    let signal = ApprovalSignal::default();
    let retained = signal.listen();
    drop(signal.listen());
    assert!(!signal.aborted());
    assert_eq!(retained.try_wait(), Err(TryRecvError::Empty));
    signal.cancel();
    assert_eq!(retained.wait(), Ok(()));
}

#[test]
fn subscription_racing_request_and_window_cancellation_cannot_miss_a_wakeup() {
    let mut policy = manager();
    for _ in 0..32 {
        let request = theme(&mut policy, "reader");
        let subscribed = request.listen();
        let ready = Barrier::new(3);
        let racing = std::thread::scope(|threads| {
            let worker = threads.spawn(|| {
                ready.wait();
                let listener = request.listen();
                assert_eq!(listener.wait_timeout(DEADLINE), Ok(()));
                listener
            });
            threads.spawn(|| {
                ready.wait();
                request.cancel();
            });
            ready.wait();
            policy.cancel_window("reader");
            worker.join().unwrap()
        });
        assert!(request.aborted());
        // The receiver can wake before the sender drops. Both cancellation
        // paths have returned by the time the thread scope exits.
        assert_eq!(racing.try_wait(), Err(TryRecvError::Disconnected));
        notified_once(&subscribed);
    }
}

#[test]
fn revocation_replacement_and_shutdown_wake_only_the_original_work() {
    let mut policy = manager();
    let old = theme(&mut policy, "reader");
    let revoked = old.listen();
    let other = theme(&mut policy, "other").listen();
    let original = policy.grants()[0].id.clone();
    assert!(policy.revoke(&original));
    notified_once(&revoked);
    notified_once(&old.listen());
    assert_eq!(other.try_wait(), Err(TryRecvError::Empty));

    let replacement = theme(&mut policy, "reader").listen();
    register(&mut policy, "reader");
    notified_once(&replacement);
    assert_eq!(other.try_wait(), Err(TryRecvError::Empty));
    let fresh = theme(&mut policy, "reader").listen();
    drop(policy);
    notified_once(&fresh);
    notified_once(&other);
}

#[test]
fn prompt_timeout_abandonment_and_success_have_distinct_lifetimes() {
    let time = Arc::new(AtomicU64::new(0));
    let clock = time.clone();
    let mut policy = RuntimePermissions::new(PermissionAdapter {
        now: Box::new(move || clock.load(Ordering::Acquire)),
        timeout_ms: 100,
        ..Default::default()
    })
    .unwrap();
    register(&mut policy, "reader");
    let prompt = |policy: &mut RuntimePermissions| {
        let ticket = policy
            .begin_approval(
                "reader",
                "theme.get",
                &[PermissionRequirement::interface("theme")],
            )
            .unwrap();
        let ApprovalProgress::Prompt(display) = policy.poll_approval(&ticket).unwrap() else {
            panic!("missing approval dialog")
        };
        (ticket, display.signal.listen())
    };
    let (expired, first) = prompt(&mut policy);
    time.store(100, Ordering::Release);
    policy.expire_pending();
    notified_once(&first);
    let allow = ApprovalAnswer::Allow(PermissionLifetime::Once);
    assert_eq!(
        policy.answer_approval(&expired, allow).unwrap_err(),
        ApprovalFailure::Cancelled
    );

    let (abandoned, second) = prompt(&mut policy);
    drop(abandoned);
    policy.expire_pending();
    notified_once(&second);
    let (approved, third) = prompt(&mut policy);
    let operation = policy.answer_approval(&approved, allow).unwrap();
    time.store(1000, Ordering::Release);
    policy.expire_pending();
    assert_eq!(third.try_wait(), Err(TryRecvError::Empty));
    operation.cancel();
    notified_once(&third);
}
