//! Behavioral tests for the synchronous and asynchronous approval paths.

use kehto_runtime::{
    ApprovalAnswer, ApprovalCancellation, ApprovalFailure, ApprovalProgress, ApprovalPrompt,
    ApprovalSignal, ApprovalTicket, PermissionAdapter, PermissionConfigError, PermissionLifetime,
    PermissionPolicyOptions, PermissionPrincipal, PermissionRequirement, PermissionRuleAction,
    RuntimePermissions, snapshot_approval_envelope,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn principal() -> PermissionPrincipal {
    PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: "a".repeat(64),
    }
}

fn manager(adapter: PermissionAdapter) -> RuntimePermissions {
    let mut permissions = RuntimePermissions::new(adapter).unwrap();
    permissions
        .register("window", principal(), &"a".repeat(64))
        .unwrap();
    permissions
}

fn theme() -> PermissionRequirement {
    PermissionRequirement::interface("theme")
}

fn approve(permissions: &mut RuntimePermissions) -> Result<ApprovalSignal, ApprovalFailure> {
    permissions.authorize("window", "theme.get", &[theme()])
}

fn queue(permissions: &mut RuntimePermissions) -> ApprovalTicket {
    permissions
        .begin_approval("window", "theme.get", &[theme()])
        .unwrap()
}

fn prompt(permissions: &mut RuntimePermissions, ticket: &ApprovalTicket) -> ApprovalPrompt {
    let ApprovalProgress::Prompt(prompt) = permissions.poll_approval(ticket).unwrap() else {
        panic!("host expected a prompt");
    };
    prompt
}

fn wait(permissions: &mut RuntimePermissions, ticket: &ApprovalTicket) {
    assert!(matches!(
        permissions.poll_approval(ticket),
        Ok(ApprovalProgress::Waiting)
    ));
}

fn allow_session() -> ApprovalAnswer {
    ApprovalAnswer::Allow(PermissionLifetime::Session)
}

#[test]
fn web_spelling_and_configuration_limits_are_explicit() {
    for (error, name) in [
        (ApprovalFailure::Busy, "busy"),
        (ApprovalFailure::Cancelled, "cancelled"),
        (ApprovalFailure::Denied, "denied"),
        (ApprovalFailure::Unavailable, "unavailable"),
        (ApprovalFailure::Capacity, "capacity"),
    ] {
        assert_eq!(error.as_str(), name);
        assert_eq!(error.to_string(), name);
        assert_eq!(json!(error), name);
    }
    assert_eq!(
        json!(allow_session()),
        json!({"effect":"allow","lifetime":"session"})
    );
    assert_eq!(json!(ApprovalAnswer::Cancel), json!({"effect":"cancel"}));
    for (max_pending, timeout_ms) in [(0, 1), (64, 0), (1, 2_147_483_648)] {
        let adapter = PermissionAdapter {
            max_pending,
            timeout_ms,
            ..Default::default()
        };
        let error = RuntimePermissions::new(adapter).err().unwrap();
        assert_eq!(error, PermissionConfigError::QueueLimits);
        assert_eq!(error.to_string(), "Invalid approval queue limits");
    }
    let adapter = PermissionAdapter {
        policy: PermissionPolicyOptions {
            max_grants: Some(0),
            ..Default::default()
        },
        ..Default::default()
    };
    let error = RuntimePermissions::new(adapter).err().unwrap();
    assert!(matches!(error, PermissionConfigError::Policy(_)));
    assert!(error.to_string().contains("maxGrants"));
}

#[test]
fn unknowns_and_invalid_requirements_never_reach_the_ui() {
    let mut runtime = manager(PermissionAdapter {
        policy: PermissionPolicyOptions {
            max_requirements: Some(1),
            ..Default::default()
        },
        ..Default::default()
    });
    assert_eq!(runtime.max_requirements(), 1);
    assert_eq!(
        approve(&mut runtime).unwrap_err(),
        ApprovalFailure::Unavailable
    );
    for requirements in [
        vec![],
        vec![PermissionRequirement::interface("theme.get")],
        vec![theme(), theme()],
    ] {
        assert_eq!(
            runtime
                .authorize("window", "theme.get", &requirements)
                .unwrap_err(),
            ApprovalFailure::Denied
        );
    }
    let mut resource = theme();
    resource.category = kehto_runtime::PermissionCategory::Resource;
    resource.operation = "theme.get".into();
    // An implicit interface takes the normalized list past this host's limit.
    assert_eq!(
        runtime
            .authorize("window", "theme.get", &[resource])
            .unwrap_err(),
        ApprovalFailure::Denied
    );
    assert_eq!(runtime.pending_count(), 0);
    assert_eq!(
        runtime
            .authorize("unregistered", "theme.get", &[theme()])
            .unwrap_err(),
        ApprovalFailure::Unavailable
    );
    assert_eq!(
        runtime.register("window", principal(), &"f".repeat(64)),
        Err(ApprovalFailure::Denied)
    );
    assert!(!runtime.is_source_active("window"));
    runtime.destroy();
    assert_eq!(
        runtime.register("window", principal(), &"a".repeat(64)),
        Err(ApprovalFailure::Cancelled)
    );
    assert_eq!(
        approve(&mut runtime).unwrap_err(),
        ApprovalFailure::Cancelled
    );
    runtime.rules_changed();
}

#[test]
fn cancellation_and_a_bad_ui_response_never_install_a_grant() {
    let mut answers = [
        ApprovalAnswer::Cancel,
        ApprovalAnswer::Allow(PermissionLifetime::Persistent),
        ApprovalAnswer::Deny(PermissionLifetime::Once),
    ]
    .into_iter();
    let mut runtime = manager(PermissionAdapter {
        prompt: Some(Box::new(move |_| answers.next().expect("broken UI"))),
        ..Default::default()
    });
    for expected in [
        ApprovalFailure::Cancelled,
        ApprovalFailure::Unavailable,
        ApprovalFailure::Denied,
        ApprovalFailure::Unavailable,
    ] {
        assert_eq!(approve(&mut runtime).unwrap_err(), expected);
        assert!(runtime.grants().is_empty());
        assert_eq!(runtime.pending_count(), 0);
    }
    let cancellation = ApprovalCancellation::default();
    let signal = cancellation.signal.clone();
    cancellation.abort();
    assert!(signal.aborted());
}

#[test]
fn equivalent_operations_queue_in_order_and_cancel_individually() {
    let mut runtime = manager(PermissionAdapter {
        max_pending: 3,
        ..Default::default()
    });
    let first = queue(&mut runtime);
    let sibling = queue(&mut runtime);
    let last = queue(&mut runtime);
    assert_eq!(runtime.pending_count(), 3);
    assert_eq!(
        runtime
            .begin_approval("window", "theme.get", &[theme()])
            .unwrap_err(),
        ApprovalFailure::Busy
    );
    let shown = prompt(&mut runtime, &first);
    assert_eq!(shown.missing, [theme()]);
    assert_eq!(
        shown.allow_lifetimes,
        [PermissionLifetime::Once, PermissionLifetime::Session]
    );
    wait(&mut runtime, &sibling);
    sibling.cancel();
    assert!(sibling.aborted());
    assert_eq!(runtime.pending_count(), 2);
    wait(&mut runtime, &last);
    // A synchronous caller must not jump the queue or leave an invisible slot occupied.
    assert_eq!(approve(&mut runtime).unwrap_err(), ApprovalFailure::Busy);
    assert_eq!(runtime.pending_count(), 2);
    let signal = runtime.answer_approval(&first, allow_session()).unwrap();
    assert!(!signal.aborted());
    assert!(matches!(
        runtime.poll_approval(&last),
        Ok(ApprovalProgress::Authorized(_))
    ));
    assert_eq!(
        runtime
            .answer_approval(&first, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert_eq!(runtime.grants().len(), 1);
    assert_eq!(runtime.pending_count(), 0);
    runtime.cancel_window("window");
    assert!(signal.aborted() && shown.signal.aborted());
    assert!(runtime.has_interface("window", "theme"));
}

#[test]
fn displayed_scopes_and_lifetimes_cannot_be_substituted_after_the_prompt() {
    let mut runtime = manager(PermissionAdapter::default());
    let mut requested = [theme(), PermissionRequirement::interface("link")];
    let ticket = runtime
        .begin_approval("window", "theme.get", &requested)
        .unwrap();
    requested.reverse();
    let duplicate = runtime
        .begin_approval("window", "theme.get", &requested)
        .unwrap();
    let mut ui = prompt(&mut runtime, &ticket);
    assert_eq!(ui.missing[0], theme());
    ui.missing.clear();
    ui.request.requirements.clear();
    ui.allow_lifetimes.push(PermissionLifetime::Persistent);
    assert_eq!(prompt(&mut runtime, &ticket).missing.len(), 2);
    wait(&mut runtime, &duplicate);
    assert_eq!(
        runtime
            .answer_approval(&duplicate, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    runtime.answer_approval(&ticket, allow_session()).unwrap();
    assert_eq!(runtime.grants().len(), 2);
    assert!(runtime.has_interface("window", "link"));
}

#[test]
fn a_cancelled_active_prompt_releases_the_next_waiter_but_never_accepts_a_late_answer() {
    let mut runtime = manager(PermissionAdapter::default());
    let first = queue(&mut runtime);
    let next = queue(&mut runtime);
    let displayed = prompt(&mut runtime, &first);
    first.cancel();
    assert!(displayed.signal.aborted());
    prompt(&mut runtime, &next);
    assert_eq!(
        runtime
            .answer_approval(&first, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    runtime
        .answer_approval(&next, ApprovalAnswer::Allow(PermissionLifetime::Once))
        .unwrap();
    assert!(runtime.grants().is_empty());
    let fresh = queue(&mut runtime);
    prompt(&mut runtime, &fresh);
    runtime.retire("window");
    assert_eq!(
        runtime
            .answer_approval(&fresh, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert!(runtime.grants().is_empty());
}

#[test]
fn a_deadline_bounds_the_decision_but_never_the_domains_execution() {
    let time = Arc::new(AtomicU64::default());
    let clock = time.clone();
    let mut runtime = manager(PermissionAdapter {
        timeout_ms: 10,
        now: Box::new(move || clock.load(Ordering::Relaxed)),
        ..Default::default()
    });
    let first = queue(&mut runtime);
    let queued = queue(&mut runtime);
    let shown = prompt(&mut runtime, &first);
    time.store(10, Ordering::Relaxed);
    runtime.expire_pending();
    assert!(shown.signal.aborted() && queued.aborted());
    assert_eq!(
        runtime
            .answer_approval(&first, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    let next = queue(&mut runtime);
    prompt(&mut runtime, &next);
    let executing = runtime.answer_approval(&next, allow_session()).unwrap();
    time.store(30_000, Ordering::Relaxed);
    assert_eq!(runtime.pending_count(), 0);
    assert!(!executing.aborted());
    drop(runtime);
    assert!(executing.aborted());
}

#[test]
fn changed_rules_cancel_live_work_while_stored_denials_still_take_precedence() {
    let allow = Arc::new(AtomicBool::new(false));
    let flag = allow.clone();
    let mut runtime = manager(PermissionAdapter {
        default_decision: Some(Box::new(move |_, _| {
            if flag.load(Ordering::Relaxed) {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Ask
            }
        })),
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Deny(PermissionLifetime::Session)
        })),
        ..Default::default()
    });
    assert_eq!(approve(&mut runtime).unwrap_err(), ApprovalFailure::Denied);
    allow.store(true, Ordering::Relaxed);
    runtime.rules_changed();
    assert_eq!(approve(&mut runtime).unwrap_err(), ApprovalFailure::Denied);
    assert!(runtime.revoke(&runtime.grants()[0].id.clone()));
    let live = approve(&mut runtime).unwrap();
    assert!(runtime.grants().is_empty());
    assert_eq!(runtime.take_invalidations(), ["window"]);
    assert!(runtime.take_invalidations().is_empty());
    runtime.rules_changed();
    assert!(live.aborted());
    assert!(runtime.has_interface("window", "theme"));
}

#[test]
fn mixed_defaults_ask_only_for_missing_scopes_and_consume_once_answers() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = seen.clone();
    let mut runtime = manager(PermissionAdapter {
        default_decision: Some(Box::new(|_, missing| {
            if missing == [theme()] {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Ask
            }
        })),
        prompt: Some(Box::new(move |shown| {
            captured.lock().unwrap().extend(shown.missing.clone());
            ApprovalAnswer::Allow(PermissionLifetime::Once)
        })),
        ..Default::default()
    });
    let link = PermissionRequirement::interface("link");
    let request = [theme(), link.clone()];
    let value = runtime
        .run("window", "link.open", &request, |_| "opened")
        .unwrap();
    assert_eq!(value, "opened");
    assert_eq!(*seen.lock().unwrap(), [link]);
    assert!(runtime.grants().is_empty());
    assert_eq!(
        runtime.run("window", "link.open", &request, |signal| signal.cancel()),
        Err(ApprovalFailure::Cancelled)
    );
}

#[test]
fn default_errors_ask_and_explicit_rule_denials_do_not_prompt() {
    let mut deny = manager(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Deny)),
        ..Default::default()
    });
    assert_eq!(approve(&mut deny).unwrap_err(), ApprovalFailure::Denied);
    let mut broken = manager(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| panic!("rule failed"))),
        prompt: Some(Box::new(|_| allow_session())),
        ..Default::default()
    });
    assert!(approve(&mut broken).is_ok());
    assert_eq!(broken.grants().len(), 1);
}

#[test]
fn gate_and_scope_changes_during_prompt_cannot_broaden_approval() {
    let gate = Arc::new(AtomicBool::new(true));
    let flag = gate.clone();
    let mut runtime = manager(PermissionAdapter {
        allowed: Some(Box::new(move |_, _, _| flag.load(Ordering::Relaxed))),
        ..Default::default()
    });
    let ticket = queue(&mut runtime);
    let shown = prompt(&mut runtime, &ticket);
    gate.store(false, Ordering::Relaxed);
    assert_eq!(
        runtime
            .answer_approval(&ticket, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert!(shown.signal.aborted());
    assert_eq!(approve(&mut runtime).unwrap_err(), ApprovalFailure::Denied);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let mut runtime = manager(PermissionAdapter {
        default_decision: Some(Box::new(move |_, reqs| {
            let count = counter.fetch_add(1, Ordering::Relaxed);
            if reqs == [theme()] && count < 3 {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Ask
            }
        })),
        ..Default::default()
    });
    let ticket = runtime
        .begin_approval(
            "window",
            "link.open",
            &[theme(), PermissionRequirement::interface("link")],
        )
        .unwrap();
    let shown = prompt(&mut runtime, &ticket);
    assert_eq!(shown.missing, [PermissionRequirement::interface("link")]);
    assert_eq!(
        runtime
            .answer_approval(&ticket, allow_session())
            .unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert!(runtime.grants().is_empty());
}

#[test]
fn snapshots_use_the_web_json_depth_node_and_utf16_budgets() {
    let mut input = json!({"type":"example.run","id":"one","payload":{"__proto__":{"safe":true},"items":[1,null,false]}});
    let snapshot = snapshot_approval_envelope(&input).unwrap();
    input["payload"]["items"][0] = json!(999);
    assert_eq!(snapshot["payload"]["items"], json!([1, null, false]));
    assert_eq!(snapshot["payload"]["__proto__"]["safe"], true);
    for n in [8191, 8192] {
        let array = Value::Array(vec![Value::Null; n]);
        assert_eq!(snapshot_approval_envelope(&array).is_some(), n == 8191);
    }
    let mut nested = Value::Null;
    for _ in 0..32 {
        nested = Value::Array(vec![nested]);
    }
    assert!(snapshot_approval_envelope(&nested).is_some());
    assert!(snapshot_approval_envelope(&Value::Array(vec![nested])).is_none());
    let astral = "💡".repeat(524_288);
    assert!(snapshot_approval_envelope(&json!(astral)).is_some());
    assert!(snapshot_approval_envelope(&json!([astral])).is_none());
}
