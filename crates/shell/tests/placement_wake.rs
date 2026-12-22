//! Scheduling host drains from worker notifications. Wakes never carry applet data.

use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, ApprovalFailure, PermissionAdapter,
    PermissionAdmissionRequest, PermissionLifetime, PermissionRequirement, Runtime, RuntimeAdapter,
    RuntimePermissions, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext, SessionEntry,
};
use kehto_shell::{
    AdmissionRuntime, RuntimeWorkerOptions, ServiceWorkerOptions, ShellRuntime,
    start_runtime_worker, start_service_worker,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

fn entry() -> SessionEntry {
    SessionEntry::new("tab", "chat", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64)))
}

fn get(id: &str) -> Value {
    json!({"type":"theme.get","id":id})
}

#[test]
fn deferred_responses_wake_once_per_burst_and_survive_a_failed_callback() {
    let (wake, hints) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        on_deliveries_pending: Some(Arc::new(move || {
            wake.send(thread::current().id()).unwrap();
            panic!("test a failing event-loop adapter")
        })),
        ..Default::default()
    };
    let mut worker = start_runtime_worker(Runtime::default(), options).unwrap();
    let token = worker.register_session(entry()).unwrap();
    worker.submit(&token, &get("first")).unwrap();
    worker.submit(&token, &get("second")).unwrap();
    assert_ne!(hints.recv_timeout(LIMIT).unwrap(), thread::current().id());
    let replies = worker.drain_deliveries();
    assert!(hints.try_recv().is_err());
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[1].message["id"], "second");
    worker.submit(&token, &get("third")).unwrap();
    hints.recv_timeout(LIMIT).unwrap();
    assert_eq!(worker.drain_deliveries()[0].message["id"], "third");
    worker.destroy();
    assert!(worker.submit(&token, &get("stale")).is_err());
    assert!(hints.try_recv().is_err());
}

struct LockedService {
    lock: Arc<Mutex<()>>,
    busy: Option<Sender<()>>,
    resume: Option<Receiver<()>>,
}

impl ServiceHandler for LockedService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1")
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let _guard = self.lock.lock().unwrap();
        if let Some(busy) = self.busy.take() {
            busy.send(()).unwrap();
            self.resume.take().unwrap().recv_timeout(LIMIT).unwrap();
        }
        send(
            json!({"type":"theme.get.result","id":message["id"],"theme": {
                "colors":{"background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"}
            }}),
        );
    }
}

#[test]
fn service_notifies_after_releasing_locks_and_rearms_after_drain() {
    let lock = Arc::new(Mutex::new(()));
    let mut options = ServiceWorkerOptions::new(LockedService {
        lock: lock.clone(),
        busy: None,
        resume: None,
    });
    let (wake, hints) = mpsc::channel();
    options.on_deliveries_pending = Some(Arc::new(move || {
        // Release the probe guard before handing control to the receiver.
        let unlocked = lock.try_lock().is_ok();
        wake.send(unlocked).unwrap();
    }));
    let mut service = start_service_worker("theme", options, Default::default()).unwrap();
    for index in 0..2 {
        service.handle_message("tab", &get(&index.to_string()), &mut |_| panic!());
        assert!(hints.recv_timeout(LIMIT).unwrap());
        let mut replies = Vec::new();
        service.drain_messages(&mut |_, message| replies.push(message));
        assert_eq!(replies[0]["id"], index.to_string());
    }
    service.fail();
    assert!(hints.recv_timeout(LIMIT).unwrap());
    service.fail();
    assert!(hints.try_recv().is_err());
}

#[test]
fn service_wake_overrides_only_its_worker_queue() {
    let (wake, hints) = mpsc::channel();
    let adapter = wake.clone();
    let worker_queue = wake.clone();
    let runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || adapter.send("context").unwrap())),
        ..Default::default()
    });
    let (busy, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut service = ServiceWorkerOptions::new(LockedService {
        lock: Arc::default(),
        busy: Some(busy),
        resume: Some(resume),
    });
    service.on_deliveries_pending = Some(Arc::new(move || wake.send("service").unwrap()));
    let options = RuntimeWorkerOptions {
        on_deliveries_pending: Some(Arc::new(move || worker_queue.send("runtime").unwrap())),
        ..Default::default()
    };
    let mut worker = start_runtime_worker(runtime, options.with_service("theme", service)).unwrap();
    let token = worker.register_session(entry()).unwrap();
    assert!(worker.handle_bound_message(&token, &get("read")).is_empty());
    started.recv_timeout(LIMIT).unwrap();
    release.send(()).unwrap();
    assert_eq!(hints.recv_timeout(LIMIT).unwrap(), "service");
    let delivered = worker.drain_deliveries();
    assert_eq!(delivered[0].message["id"], "read");
    // Delivery through the original service endpoint uses the adapter's
    // notification even when queue-specific callbacks are present.
    let observed: Vec<_> = hints.try_iter().collect();
    assert!(observed.contains(&"context"));
    assert!(!observed.contains(&"runtime"));
    worker.destroy();
}

#[test]
fn detaching_a_service_suppresses_wakes_for_results_already_in_flight() {
    let (wake, hints) = mpsc::channel();
    let (busy, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let service = LockedService {
        lock: Arc::default(),
        busy: Some(busy),
        resume: Some(resume),
    };
    let mut options = ServiceWorkerOptions::new(service);
    options.on_deliveries_pending = Some(Arc::new(move || wake.send(()).unwrap()));
    let mut service = start_service_worker("theme", options, Default::default()).unwrap();
    service.handle_message("tab", &get("read"), &mut |_| panic!());
    started.recv_timeout(LIMIT).unwrap();
    service.on_unregistered();
    release.send(()).unwrap();
    service.flush().unwrap();
    service.drain_messages(&mut |_, _| panic!("detached attachment delivered a reply"));
    assert!(hints.try_recv().is_err());
}

struct PauseFirstPoll {
    polls: Sender<()>,
    resume: Option<Receiver<()>>,
}

impl ServiceHandler for PauseFirstPoll {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1")
    }

    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}

    fn drain_messages(&mut self, _: &mut dyn FnMut(&str, Value)) {
        self.polls.send(()).unwrap();
        if let Some(wait) = self.resume.take() {
            wait.recv_timeout(LIMIT).unwrap();
        }
    }
}

#[test]
fn a_backend_wake_during_an_unfinished_poll_schedules_another_drain() {
    let (wake, hints) = mpsc::channel();
    let (polls, seen) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut options = ServiceWorkerOptions::new(PauseFirstPoll {
        polls,
        resume: Some(resume),
    });
    options.on_deliveries_pending = Some(Arc::new(move || wake.send(()).unwrap()));
    let mut service = start_service_worker("theme", options, Default::default()).unwrap();
    service.drain_messages(&mut |_, _| panic!());
    seen.recv_timeout(LIMIT).unwrap();
    // A native event arrives just after the first poll read its backend.
    service.drain_messages(&mut |_, _| panic!());
    service.drain_messages(&mut |_, _| panic!());
    release.send(()).unwrap();
    hints.recv_timeout(LIMIT).unwrap();
    assert!(seen.try_recv().is_err());
    service.drain_messages(&mut |_, _| panic!());
    seen.recv_timeout(LIMIT).unwrap();
}

struct Context(Sender<ServiceRuntimeContext>);

impl ServiceHandler for Context {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("observer", "1")
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.0.send(context).unwrap();
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
}

#[test]
fn transient_policy_contention_neither_authorizes_nor_retires_deferred_work() {
    for deferred_replies in [false, true] {
        exercise_contention(deferred_replies);
    }
}

fn exercise_contention(deferred_replies: bool) {
    // Pause a policy step at its injected clock. UI prompts may be answered
    // outside this lock, so the clock isolates the exact contested period.
    let pause = Arc::new(AtomicBool::new(false));
    let pause_clock = pause.clone();
    let (entered, busy) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let permissions = RuntimePermissions::new(PermissionAdapter {
        now: Box::new(move || {
            if pause_clock.swap(false, Ordering::AcqRel) {
                entered.send(()).unwrap();
                resume.recv_timeout(LIMIT).unwrap();
            }
            42
        }),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let (capture, registered) = mpsc::channel();
    runtime.register_service("observer", Context(capture));
    let context = registered.try_recv().unwrap();
    let (wake, hints) = mpsc::channel();
    let mut worker = start_runtime_worker(
        runtime,
        RuntimeWorkerOptions {
            deferred_replies,
            on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
            ..Default::default()
        },
    )
    .unwrap();
    let principal = entry().permission_principal.unwrap();
    let request = PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    };
    let Some(AdmissionProgress::Prompt { ticket, .. }) =
        worker.begin_document_admission("tab", &entry().identity(), principal.clone(), &request)
    else {
        panic!("no prompt")
    };
    let Some(AdmissionProgress::Complete(proof)) = worker
        .answer_document_admission(ticket, ApprovalAnswer::Allow(PermissionLifetime::Session))
    else {
        panic!("no proof")
    };
    let token = worker.register_admitted_session(entry(), &proof).unwrap();
    for retire in [false, true] {
        let context = context.clone();
        worker.submit(&token, &get("before")).unwrap();
        worker.submit(&token, &get("next")).unwrap();
        assert!(worker.is_current(&token));
        pause.store(true, Ordering::Release);
        let operation = thread::spawn(move || {
            context.authorize_operation(
                "tab",
                "theme.get",
                &[PermissionRequirement::interface("theme")],
            )
        });
        busy.recv_timeout(LIMIT).unwrap();
        assert_eq!(
            worker.check_admission("tab", &principal, &proof),
            Err(ApprovalFailure::Busy)
        );
        assert!(worker.is_live(&token));
        assert!(!worker.is_current(&token));
        let attempt = worker.try_handle_bound_message(&token, &get("during"));
        if deferred_replies {
            assert_eq!(attempt, Ok(Vec::new()));
        } else {
            assert_eq!(attempt, Err(ApprovalFailure::Busy));
            worker.submit(&token, &get("during")).unwrap();
        }
        // Drain immediately, even if the worker has not reached "during" yet.
        // Only the two successful submissions should have produced a wake.
        assert!(worker.drain_deliveries().is_empty());
        let initial_wakes = hints.try_iter().count();
        // A second blocked submission after the drain must not signal merely
        // because replies from the first burst are still waiting for permission.
        worker.submit(&token, &get("later")).unwrap();
        assert!(worker.is_live(&token));
        if deferred_replies && !retire {
            // Observe an idle retry without posting work or polling the runtime.
            // One in-progress drain may still be updating the command count.
            let count = || worker.get_runtime_worker_stats().unwrap().messages;
            let target = count() + 2;
            let started = std::time::Instant::now();
            while count() < target {
                assert!(started.elapsed() < LIMIT);
                thread::park_timeout(Duration::from_millis(1));
            }
        }
        let blocked_wakes = hints.try_iter().count();
        release.send(()).unwrap();
        operation.join().unwrap().unwrap();
        // Finish the paused operation before reporting a failed assertion.
        assert_eq!(initial_wakes, 1);
        assert_eq!(blocked_wakes, 0);
        if retire {
            assert!(worker.destroy_bound_window(&token));
            assert!(worker.drain_deliveries().is_empty());
            break;
        }
        hints.recv_timeout(LIMIT).unwrap();
        let replies = worker.drain_deliveries();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0].message["id"], "before");
        assert_eq!(replies[1].message["id"], "next");
        assert_eq!(replies[2].message["id"], "during");
        assert_eq!(replies[3].message["id"], "later");
        assert!(worker.drain_deliveries().is_empty());
    }
    worker.destroy();
    assert_eq!(
        worker.try_handle_bound_message(&token, &get("closed")),
        Err(ApprovalFailure::Unavailable)
    );
}
