//! Nonblocking host prompts retain exactly the proposed verified document.

use super::support;

use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionAdmissionStatus, PermissionLifetime,
    PermissionRequirement, Runtime, RuntimeAdapter, RuntimePermissions,
};
use kehto_shell::{
    ApprovalListener,
    BrowserAdmissionProgress::{Prepared, Prompt, Waiting},
    BrowserAdmissionRequest, BrowserAdmissionTicket, CapabilityHooks, OriginIdentity, ShellBridge,
    ShellBridgeOptions, ShellError, create_shell_bridge,
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use support::artifact;

fn runtime() -> Runtime {
    Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(PermissionAdapter::default()).unwrap()),
        ..Default::default()
    })
}

fn request() -> BrowserAdmissionRequest {
    BrowserAdmissionRequest::new("desk", &artifact("theme"), ["theme", "shell", "storage"])
}

fn start(host: &mut ShellBridge) -> BrowserAdmissionTicket {
    let Prompt { ticket, mut prompt } = host.begin_browser_admission(request()).unwrap() else {
        panic!("missing approval")
    };
    assert_eq!(ticket.window_id(), "desk");
    assert_eq!(prompt.missing, [PermissionRequirement::interface("theme")]);
    assert_eq!(
        prompt.request.principal,
        OriginIdentity::from(&artifact("theme")).principal()
    );
    assert_eq!(prompt.allow_lifetimes, [PermissionLifetime::Session]);
    // The host's display snapshot has no authority over the stored decision.
    prompt.missing[0] = PermissionRequirement::interface("identity");
    ticket
}

const ALLOW: ApprovalAnswer = ApprovalAnswer::Allow(PermissionLifetime::Session);

#[test]
fn prompts_yield_to_the_host_without_exposing_a_half_approved_document() {
    let mut host = create_shell_bridge(runtime());
    let ticket = start(&mut host);
    assert!(host.origin_registry().get_frame_id("desk").is_none());
    assert!(!host.runtime().session_registry().is_registered("desk"));
    let Prompt { ticket, prompt } = host.poll_browser_admission(ticket).unwrap() else {
        panic!("prompt lost")
    };
    assert_eq!(prompt.missing, [PermissionRequirement::interface("theme")]);
    let Prompt { ticket, prompt } = host.answer_browser_admission(ticket, ALLOW).unwrap() else {
        panic!("optional scope omitted")
    };
    assert_eq!(
        prompt.missing,
        [PermissionRequirement::interface("storage")]
    );
    let deny = ApprovalAnswer::Deny(PermissionLifetime::Once);
    let Prepared(doc) = host.answer_browser_admission(ticket, deny).unwrap() else {
        panic!("denied optional domain blocked launch")
    };
    assert_eq!(doc.environment.capabilities.domains, ["shell", "theme"]);
    assert!(!host.is_bound(doc.frame_id));
    assert!(host.accept_hello(doc.frame_id));
    let out = host.handle_message(doc.frame_id, &json!({"type":"theme.get","id":"a"}));
    assert_eq!(out[0].message["id"], "a");
}

#[test]
fn queued_optional_decision_resumes_after_an_equivalent_prompt_is_cancelled() {
    let mut host = create_shell_bridge(runtime());
    let ticket = start(&mut host);
    let prior = host
        .runtime_mut()
        .with_permissions(|p| {
            p.begin_approval(
                "desk",
                "storage.keys",
                &[PermissionRequirement::interface("storage")],
            )
        })
        .unwrap()
        .unwrap();
    let Waiting(ticket) = host.answer_browser_admission(ticket, ALLOW).unwrap() else {
        panic!("simultaneous duplicate prompt")
    };
    prior.cancel();
    let Prompt { ticket, prompt } = host.poll_browser_admission(ticket).unwrap() else {
        panic!("queue did not resume")
    };
    assert_eq!(
        prompt.missing,
        [PermissionRequirement::interface("storage")]
    );
    let Prepared(doc) = host.answer_browser_admission(ticket, ALLOW).unwrap() else {
        panic!("launch not approved")
    };
    assert_eq!(
        doc.environment.capabilities.domains,
        ["shell", "storage", "theme"]
    );
    assert!(host.accept_hello(doc.frame_id));
}

#[test]
fn replacing_or_cancelling_a_pending_launch_invalidates_old_answers() {
    let mut host = create_shell_bridge(runtime());
    let Prompt {
        ticket: first,
        prompt,
    } = host.begin_browser_admission(request()).unwrap()
    else {
        panic!("missing approval")
    };
    let pending: ApprovalListener = prompt.signal.listen();
    assert_eq!(
        pending.try_wait(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
    let latest = start(&mut host);
    assert_eq!(pending.try_wait(), Ok(()));
    assert!(matches!(
        host.answer_browser_admission(first, ALLOW),
        Err(ShellError::AdmissionUnavailable)
    ));
    latest.cancel();
    assert!(matches!(
        host.poll_browser_admission(latest),
        Err(ShellError::Admission {
            status: PermissionAdmissionStatus::Cancelled,
            ..
        })
    ));
    assert_eq!(
        host.runtime_mut()
            .with_permissions(|p| p.is_source_active("desk")),
        Some(false)
    );
    let blocked = start(&mut host);
    host.runtime_mut()
        .block(&OriginIdentity::from(&artifact("theme")).identity());
    assert!(matches!(
        host.answer_browser_admission(blocked, ALLOW),
        Err(ShellError::Blocked)
    ));
    let mut direct = create_shell_bridge(Runtime::default());
    assert!(matches!(
        direct.begin_browser_admission(request()),
        Err(ShellError::AdmissionUnavailable)
    ));
}

#[test]
fn an_answer_is_not_applied_after_host_policy_changes_the_proposed_environment() {
    let allow = Arc::new(AtomicBool::new(true));
    let visible = allow.clone();
    let capabilities = CapabilityHooks {
        resolve_environment: Some(Box::new(move |_, available| {
            let mut env = available.clone();
            if !visible.load(Ordering::Acquire) {
                env.capabilities.domains.retain(|d| d != "storage");
            }
            env
        })),
        ..Default::default()
    };
    let mut host = ShellBridge::with_options(
        runtime(),
        ShellBridgeOptions {
            capabilities,
            ..Default::default()
        },
    );
    let ticket = start(&mut host);
    allow.store(false, Ordering::Release);
    assert!(matches!(
        host.answer_browser_admission(ticket, ALLOW),
        Err(ShellError::AdmissionUnavailable)
    ));
    assert_eq!(
        host.runtime_mut()
            .with_permissions(|p| p.is_source_active("desk")),
        Some(false)
    );
    let ticket = start(&mut host);
    let Prepared(doc) = host.answer_browser_admission(ticket, ALLOW).unwrap() else {
        panic!("fresh answer ignored")
    };
    assert_eq!(doc.environment.capabilities.domains, ["shell", "theme"]);
}

#[test]
fn late_identity_policy_changes_recheck_the_original_grant_ceiling_before_insertion_and_hello() {
    let available = Arc::new(AtomicBool::new(true));
    let visible = available.clone();
    let capabilities = CapabilityHooks {
        resolve_environment: Some(Box::new(move |origin, offered| {
            let mut env = offered.clone();
            if !offered.capabilities.supports("storage")
                || (origin.d_tag == "theme" && !visible.load(Ordering::Acquire))
            {
                env.capabilities.domains.retain(|d| d != "theme");
            }
            env
        })),
        ..Default::default()
    };
    let mut host = ShellBridge::with_options(
        runtime(),
        ShellBridgeOptions {
            capabilities,
            ..Default::default()
        },
    );
    for insertion in [true, false] {
        let ticket = start(&mut host);
        let Prompt { ticket, .. } = host.answer_browser_admission(ticket, ALLOW).unwrap() else {
            panic!("optional scope omitted")
        };
        let Prepared(doc) = host
            .answer_browser_admission(ticket, ApprovalAnswer::Deny(PermissionLifetime::Once))
            .unwrap()
        else {
            panic!("optional denial prevented launch")
        };
        assert_eq!(doc.environment.capabilities.domains, ["shell", "theme"]);
        assert!(host.can_mount(doc.frame_id));
        available.store(false, Ordering::Release);
        if insertion {
            assert!(!host.can_mount(doc.frame_id));
        }
        assert!(!host.accept_hello(doc.frame_id));
        assert_eq!(
            host.runtime_mut()
                .with_permissions(|p| p.is_source_active("desk")),
            Some(false)
        );
        available.store(true, Ordering::Release);
    }
}
