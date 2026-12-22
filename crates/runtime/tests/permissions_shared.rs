//! Policy coordination across runtime, host dialog and service worker boundaries.

use kehto_rate_limit::{
    RateLimitAction, create_rate_limiter, default_prompt_rate_limit_config,
    default_rate_limit_config,
};
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, ApprovalFailure, ApprovalSignal, FocusContext,
    PermissionAdapter, PermissionAdmissionRequest, PermissionAdmissionStatus, PermissionLifetime,
    PermissionRequirement, PermissionRuleAction, Runtime, RuntimeAdapter, RuntimePermissions,
    ServiceDescriptor, ServiceHandler, ServiceRuntimeContext, SessionEntry,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

struct Capture(mpsc::Sender<ServiceRuntimeContext>);

impl ServiceHandler for Capture {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.0.send(context).unwrap();
    }

    fn handle_message(
        &mut self,
        _: &str,
        _: &serde_json::Value,
        _: &mut dyn FnMut(serde_json::Value),
    ) {
        panic!("this host test calls the service context directly")
    }
}

fn service(runtime: &mut Runtime) -> ServiceRuntimeContext {
    let (capture, registration) = mpsc::channel();
    runtime.register_service("theme", Capture(capture));
    registration.recv().unwrap()
}

fn entry(window_id: &str) -> SessionEntry {
    let publisher = if window_id == "reader" { "b" } else { "c" };
    SessionEntry::new(window_id, "feed", "a".repeat(64))
        .with_manifest_key(format!("nip5d:15129:{}", publisher.repeat(64)))
        .with_domains(["theme"])
}

fn launch() -> PermissionAdmissionRequest {
    PermissionAdmissionRequest {
        available: vec!["theme".into(), "link".into()],
        required: vec!["theme".into()],
        optional: vec!["link".into()],
        ..Default::default()
    }
}

fn read(
    context: &ServiceRuntimeContext,
    window_id: &str,
) -> Result<ApprovalSignal, ApprovalFailure> {
    context.authorize_with_signal(
        window_id,
        "theme.get",
        &[PermissionRequirement::interface("theme")],
    )
}

const SESSION: ApprovalAnswer = ApprovalAnswer::Allow(PermissionLifetime::Session);
const DEADLINE: Duration = Duration::from_secs(10);

fn dialog_runtime() -> (Runtime, mpsc::Receiver<()>) {
    let (opened, shown) = mpsc::channel();
    let manager = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |prompt| {
            let withdrawn = prompt.signal.listen();
            opened.send(()).unwrap();
            withdrawn.wait_timeout(DEADLINE).unwrap();
            SESSION
        })),
        ..Default::default()
    })
    .unwrap();
    let runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(manager),
        ..Default::default()
    });
    (runtime, shown)
}

#[test]
fn an_aborted_dialog_settles_before_the_canceller_releases_the_policy_lock() {
    let (mut runtime, shown) = dialog_runtime();
    let context = service(&mut runtime);
    runtime.register_session(entry("reader"));
    let (finish, result) = mpsc::channel();
    let worker = std::thread::spawn(move || finish.send(read(&context, "reader")).unwrap());
    shown.recv_timeout(DEADLINE).unwrap();
    runtime
        .with_permissions(|policy| {
            policy.cancel_window("reader");
            assert_eq!(
                result.recv_timeout(DEADLINE).unwrap().unwrap_err(),
                ApprovalFailure::Cancelled
            );
            assert!(policy.grants().is_empty());
        })
        .unwrap();
    worker.join().unwrap();
}

#[test]
fn a_dialog_worker_wakes_on_service_removal_without_holding_the_policy_lock() {
    let (mut runtime, shown) = dialog_runtime();
    let context = service(&mut runtime);
    let source = runtime.register_session(entry("reader"));
    let approval = std::thread::spawn(move || {
        let outcome = read(&context, "reader");
        // The worker can safely reenter the service after cancellation.
        assert!(context.endpoint("reader").is_none());
        outcome
    });
    shown.recv_timeout(DEADLINE).unwrap();
    assert_eq!(
        runtime.with_permissions(|policy| policy.pending_count()),
        Some(1)
    );
    runtime.unregister_service("theme");
    assert_eq!(
        approval.join().unwrap().unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert_eq!(
        runtime.with_permissions(|policy| policy.pending_count()),
        Some(0)
    );
    assert!(runtime.is_current(&source));
}

#[test]
fn a_service_prompt_keeps_other_windows_live_and_cannot_outlast_its_service() {
    let (opened, shown) = mpsc::channel();
    let (finish, chosen) = mpsc::channel();
    let trusted = entry("trusted").permission_principal.unwrap();
    let manager = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(move |request, _| {
            if request.principal == trusted {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Ask
            }
        })),
        prompt: Some(Box::new(move |prompt| {
            opened.send(prompt.signal.clone()).unwrap();
            chosen.recv_timeout(DEADLINE).unwrap()
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(manager),
        ..Default::default()
    });
    let context = service(&mut runtime);
    let first = runtime.register_session(entry("reader"));
    let sibling = runtime.register_session(entry("trusted"));
    let worker = context.clone();
    let approval = std::thread::spawn(move || read(&worker, "reader"));
    let dialog = shown.recv_timeout(DEADLINE).unwrap();
    assert!(runtime.is_current(&first));
    assert!(runtime.is_current(&sibling));
    assert!(!read(&context, "trusted").unwrap().aborted());
    assert_eq!(read(&context, "reader").unwrap_err(), ApprovalFailure::Busy);
    assert!(shown.try_recv().is_err());

    runtime.unregister_service("theme");
    assert!(dialog.aborted());
    finish.send(SESSION).unwrap();
    assert_eq!(
        approval.join().unwrap().unwrap_err(),
        ApprovalFailure::Cancelled
    );
    assert_eq!(runtime.with_permissions(|p| p.grants().len()), Some(0));
    assert!(runtime.is_current(&sibling));
    assert!(runtime.is_live(&first));
}

#[test]
fn a_declined_answer_after_concurrent_contention_is_never_replayed() {
    let (opened, shown) = mpsc::channel();
    let (finish, chosen) = mpsc::channel();
    let manager = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |prompt| {
            opened.send(prompt.signal.clone()).unwrap();
            chosen.recv_timeout(DEADLINE).unwrap()
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(manager),
        ..Default::default()
    });
    let context = service(&mut runtime);
    let token = runtime.register_session(entry("reader"));
    let approval = std::thread::spawn(move || read(&context, "reader"));
    let dialog = shown.recv_timeout(DEADLINE).unwrap();
    runtime
        .with_permissions(|policy| {
            finish.send(SESSION).unwrap();
            assert_eq!(approval.join().unwrap().unwrap_err(), ApprovalFailure::Busy);
            assert!(dialog.aborted());
            assert_eq!(policy.pending_count(), 0);
            assert!(policy.grants().is_empty());
        })
        .unwrap();
    assert!(runtime.is_current(&token));
}

fn focused_runtime(focused: Arc<AtomicBool>) -> Runtime {
    let mut prompts = default_prompt_rate_limit_config();
    prompts.capacity = 2.0;
    prompts.unfocused_multiplier = 0.25;
    let mut operations = default_rate_limit_config();
    operations.capacity = 2.0;
    operations.action = RateLimitAction::Block;
    let manager = RuntimePermissions::new(PermissionAdapter {
        now: Box::new(|| 0),
        prompt_rate_limiter: Some(Box::new(create_rate_limiter(prompts).unwrap())),
        rate_limiter: Some(Box::new(create_rate_limiter(operations).unwrap())),
        prompt: Some(Box::new(|_| SESSION)),
        ..Default::default()
    })
    .unwrap();
    Runtime::new(RuntimeAdapter {
        permissions: Some(manager),
        get_focus_context: Some(Box::new(move |window_id| {
            assert_eq!(window_id, "reader");
            FocusContext {
                focused: focused.load(Ordering::Acquire),
                ms_since_focus_gain: None,
            }
        })),
        ..Default::default()
    })
}

#[test]
fn an_unfocused_source_is_limited_before_its_first_dialog_in_both_launch_paths() {
    let document = entry("reader");
    let policy = document.permission_principal.clone().unwrap();
    let mut runtime = focused_runtime(Arc::new(AtomicBool::new(false)));
    let result = runtime
        .prepare_admission_for("reader", &document.identity(), policy.clone(), &launch())
        .unwrap();
    assert_eq!(result.status, PermissionAdmissionStatus::Busy);
    let Some(AdmissionProgress::Complete(result)) =
        runtime.begin_document_admission("reader", &document.identity(), policy, &launch())
    else {
        panic!("an unfocused window must not prompt")
    };
    assert_eq!(result.status, PermissionAdmissionStatus::Busy);
}

#[test]
fn focus_changes_apply_before_optional_prompts_and_delayed_service_work() {
    let document = entry("reader");
    let policy = document.permission_principal.clone().unwrap();
    let focused = Arc::new(AtomicBool::new(true));
    let mut runtime = focused_runtime(focused.clone());
    let context = service(&mut runtime);
    let Some(AdmissionProgress::Prompt { ticket, prompt }) =
        runtime.begin_document_admission("reader", &document.identity(), policy, &launch())
    else {
        panic!("expected first prompt")
    };
    assert_eq!(prompt.missing, [PermissionRequirement::interface("theme")]);
    focused.store(false, Ordering::Release);
    let Some(AdmissionProgress::Complete(admission)) =
        runtime.answer_document_admission(ticket, SESSION)
    else {
        panic!("the second optional interface was outside the current focus budget")
    };
    assert_eq!(admission.domains, ["theme"]);
    let token = runtime
        .register_admitted_session(document, &admission)
        .unwrap();
    assert!(runtime.is_current(&token));
    focused.store(true, Ordering::Release);
    assert!(!read(&context, "reader").unwrap().aborted());
    focused.store(false, Ordering::Release);
    assert_eq!(read(&context, "reader").unwrap_err(), ApprovalFailure::Busy);
}

#[test]
fn a_failing_focus_provider_never_spends_an_implicit_foreground_allowance() {
    let manager = RuntimePermissions::new(PermissionAdapter {
        rate_limiter: Some(Box::new(
            create_rate_limiter(default_rate_limit_config()).unwrap(),
        )),
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(manager),
        get_focus_context: Some(Box::new(|_| panic!("host focus unavailable"))),
        ..Default::default()
    });
    let context = service(&mut runtime);
    let token = runtime.register_session(entry("reader"));
    assert_eq!(
        read(&context, "reader").unwrap_err(),
        ApprovalFailure::Unavailable
    );
    assert!(runtime.is_current(&token));
}
