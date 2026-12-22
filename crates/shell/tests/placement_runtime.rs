//! Host-thread parity for runtime-worker-placement.test.ts. NAP-THEME at
//! napplet/naps 005a70f supplies the operation, correlation and push vectors.

use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionAdmissionRequest, PermissionLifetime, Runtime,
    RuntimeAdapter, RuntimePermissions, ServiceDescriptor, ServiceHandler, SessionEntry,
};
use kehto_shell::{
    RuntimePlacement, RuntimeWorker, RuntimeWorkerOptions, RuntimeWorkerPolicy, ServicePlacement,
    ServiceWorkerOptions, ShellRuntime, WorkerError, create_shell_bridge, media_channel,
    start_runtime_worker,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

fn entry() -> SessionEntry {
    SessionEntry::new("tab", "chat", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64)))
}

fn get(id: &str) -> Value {
    json!({"type":"theme.get","id":id})
}

fn theme() -> Value {
    json!({"colors":{"background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"}})
}

fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::park_timeout(Duration::from_millis(1));
    }
}

fn configured(options: RuntimeWorkerOptions) -> RuntimeWorker {
    start_runtime_worker(Runtime::default(), options).unwrap()
}

#[test]
fn same_host_api_and_wire_envelopes_in_both_placements() {
    fn exercise(mut runtime: impl ShellRuntime) -> Vec<Value> {
        assert!(runtime.is_available());
        assert!(!runtime.has_permissions());
        let registration = runtime.register_session(entry()).unwrap();
        assert!(runtime.register_session(entry()).is_none());
        assert!(runtime.is_current(&registration));
        assert!(runtime.is_live(&registration));
        assert!(!runtime.is_blocked(&entry().identity()));
        assert!(runtime.list_services().is_empty());
        let mut replies = runtime.handle_bound_message(&registration, &get("read"));
        assert_eq!(replies[0].token, registration);
        assert_eq!(replies[0].message["type"], "theme.get.result");
        assert_eq!(replies[0].message["id"], "read");
        let push = json!({"type":"theme.changed","theme":theme()});
        replies.push(runtime.send_to_eligible_napplet("tab", &push).unwrap());
        assert_eq!(replies[1].message, push);
        assert!(runtime.inject_event("notes", &json!({})).is_empty());
        assert!(runtime.destroy_bound_window(&registration));
        let next = runtime.register_session(entry()).unwrap();
        assert!(!runtime.destroy_bound_window(&registration));
        assert!(runtime.is_current(&next));
        assert!(!runtime.is_current(&registration));
        assert!(!runtime.is_live(&registration));
        assert!(
            runtime
                .handle_bound_message(&registration, &get("stale"))
                .is_empty()
        );
        assert!(runtime.drain_deliveries().is_empty());
        runtime.destroy();
        assert!(!runtime.is_available());
        replies
            .into_iter()
            .map(|delivery| delivery.message)
            .collect()
    }
    let worker = configured(Default::default());
    assert_eq!(worker.runtime_placement(), RuntimePlacement::Worker);
    assert_eq!(exercise(Runtime::default()), exercise(worker));
}

#[test]
fn admission_proofs_remain_owned_by_the_issuing_worker_and_document() {
    let allowed = Arc::new(AtomicBool::new(true));
    let shared = allowed.clone();
    let permissions = RuntimePermissions::new(PermissionAdapter {
        allowed: Some(Box::new(move |_, _, _| shared.load(Ordering::Acquire))),
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    let runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
    assert!(worker.has_permissions());
    let request = PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    };
    let prepare = |worker: &mut RuntimeWorker| {
        worker
            .prepare_admission(
                "tab",
                &entry().identity(),
                entry().permission_principal.unwrap(),
                &request,
            )
            .unwrap()
    };
    let first = prepare(&mut worker);
    let principal = entry().permission_principal.unwrap();
    assert!(worker.check_admission("tab", &principal, &first).unwrap());
    worker.cancel_admission("tab", &first);
    assert!(!worker.check_admission("tab", &principal, &first).unwrap());
    assert!(worker.register_admitted_session(entry(), &first).is_none());
    let second = prepare(&mut worker);
    worker.cancel_admission("tab", &first);
    assert!(second.is_admitted());
    assert_eq!(second.domains, ["theme"]);
    let token = worker.register_admitted_session(entry(), &second).unwrap();
    assert_eq!(
        worker.handle_bound_message(&token, &get("t1"))[0].message["id"],
        "t1"
    );
    worker.submit(&token, &get("deferred")).unwrap();
    assert!(worker.is_current(&token));
    allowed.store(false, Ordering::Release);
    assert!(!worker.is_live(&token));
    assert!(worker.drain_deliveries().is_empty());
    allowed.store(true, Ordering::Release);
    assert!(worker.drain_deliveries().is_empty());
    worker.destroy();
    assert!(!worker.is_available());
}

#[test]
fn an_old_delivery_remains_revoked_after_a_grant_returns() {
    let mut worker = configured(Default::default());
    let token = worker.register_session(entry()).unwrap();
    worker.submit(&token, &get("original")).unwrap();
    let original = worker.drain_deliveries().pop().unwrap();
    let lease = original.lease();
    assert!(!original.is_revoked());
    worker
        .sync_host_state(|runtime| {
            let id = entry().identity();
            assert!(runtime.revoke(&id, "theme:read"));
            assert!(runtime.grant(&id, "theme:read"));
        })
        .unwrap();
    assert!(worker.is_current(&token));
    assert!(original.is_revoked());
    assert!(lease.is_revoked());
    worker.submit(&token, &get("fresh")).unwrap();
    let fresh = worker.drain_deliveries().pop().unwrap();
    assert_eq!(fresh.message["id"], "fresh");
    assert!(!fresh.is_revoked());
}

#[test]
fn deferred_responses_are_ordered_and_retired_with_their_source() {
    let mut worker = configured(RuntimeWorkerOptions {
        deferred_replies: true,
        policy: RuntimeWorkerPolicy {
            activity_interval_ms: 0.0,
            rpc_timeout_ms: 0.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let first = worker.register_session(entry()).unwrap();
    assert!(worker.drain_activity().unwrap().is_empty());
    assert!(worker.handle_bound_message(&first, &get("t1")).is_empty());
    worker.submit(&first, &get("t2")).unwrap();
    let ids = worker
        .drain_deliveries()
        .into_iter()
        .map(|d| d.message["id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["t1", "t2"]);
    assert_eq!(worker.drain_activity().unwrap(), ["tab"]);
    assert!(worker.drain_activity().unwrap().is_empty());
    worker.submit(&first, &get("before-close")).unwrap();
    assert!(worker.destroy_bound_window(&first));
    let second = worker.register_session(entry()).unwrap();
    worker.submit(&first, &get("after-close")).unwrap();
    assert!(worker.drain_deliveries().is_empty());
    assert!(worker.drain_activity().unwrap().is_empty());
    worker.submit(&second, &get("before-block")).unwrap();
    worker
        .sync_host_state(|runtime| runtime.block(&entry().identity()))
        .unwrap();
    assert!(worker.is_blocked(&entry().identity()));
    assert!(worker.drain_deliveries().is_empty());
    worker.sync_host_state(Runtime::destroy).unwrap();
    assert!(!worker.is_available());
}

#[derive(Default)]
struct Theme {
    pause: Option<Receiver<()>>,
    observed: Option<Sender<()>>,
    teardown: Option<Receiver<()>>,
    count: usize,
    reject_registration: bool,
}

impl ServiceHandler for Theme {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1")
    }

    fn handle_message(&mut self, _: &str, request: &Value, send: &mut dyn FnMut(Value)) {
        if let Some(observed) = self.observed.take() {
            observed.send(()).unwrap();
        }
        if let Some(pause) = self.pause.take() {
            pause.recv().unwrap();
        }
        for _ in 0..self.count.max(1) {
            send(json!({"type":"theme.get.result","id":request["id"],"theme":theme()}));
        }
    }

    fn on_registered(&mut self, _: kehto_runtime::ServiceRuntimeContext) {
        assert!(!self.reject_registration, "cannot attach");
    }

    fn on_window_destroyed(&mut self, _: &str) {
        if let Some(teardown) = self.teardown.take() {
            teardown.recv().unwrap();
        }
    }
}

#[test]
fn a_busy_runtime_still_accepts_nonblocking_submissions_in_order() {
    let (observed, seen) = mpsc::channel();
    let (release, pause) = mpsc::channel();
    let mut runtime = Runtime::default();
    runtime.register_service(
        "theme",
        Theme {
            pause: Some(pause),
            observed: Some(observed),
            ..Default::default()
        },
    );
    let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
    let token = worker.register_session(entry()).unwrap();
    worker.submit(&token, &get("a")).unwrap();
    seen.recv_timeout(Duration::from_secs(3)).unwrap();
    worker.submit(&token, &get("b")).unwrap();
    release.send(()).unwrap();
    let replies = worker.drain_deliveries();
    assert_eq!(replies[0].message["id"], "a");
    assert_eq!(replies[1].message["id"], "b");
}

#[test]
fn setup_failures_and_conflicts_are_reported_before_any_service_placement() {
    let rejected = RuntimeWorkerOptions {
        setup: Some(Box::new(|_, _| Err("failed to attach host".into()))),
        ..Default::default()
    };
    assert_eq!(
        start_runtime_worker(Runtime::default(), rejected).err(),
        Some(WorkerError::SetupFailed("failed to attach host".into()))
    );
    let missing = RuntimeWorkerOptions {
        setup: Some(Box::new(|_, _| {
            panic!("configuration must be validated first")
        })),
        service_placement: BTreeMap::from([("theme".into(), ServicePlacement::Worker)]),
        ..Default::default()
    };
    assert_eq!(
        start_runtime_worker(Runtime::default(), missing).err(),
        Some(WorkerError::MissingWorker("theme".into()))
    );
    let conflict = RuntimeWorkerOptions {
        setup: Some(Box::new(|runtime, _| {
            runtime.register_service("theme", Theme::default());
            Ok(())
        })),
        ..Default::default()
    }
    .with_service(
        "theme",
        ServiceWorkerOptions::setup(|_| -> Result<Theme, String> {
            panic!("conflicting service must never start")
        }),
    );
    assert_eq!(
        start_runtime_worker(Runtime::default(), conflict).err(),
        Some(WorkerError::Conflict("theme".into()))
    );
    let failed = RuntimeWorkerOptions::default().with_service(
        "theme",
        ServiceWorkerOptions::setup(|_| Err::<Theme, _>("service unavailable".to_string())),
    );
    assert_eq!(
        start_runtime_worker(Runtime::default(), failed).err(),
        Some(WorkerError::SetupFailed("service unavailable".into()))
    );
    let unattached = RuntimeWorkerOptions::default().with_service(
        "theme",
        ServiceWorkerOptions::new(Theme {
            reject_registration: true,
            ..Default::default()
        }),
    );
    assert_eq!(
        start_runtime_worker(Runtime::default(), unattached).err(),
        Some(WorkerError::SetupFailed("theme registration failed".into()))
    );
    let mut destroyed = Runtime::default();
    destroyed.destroy();
    assert_eq!(
        start_runtime_worker(destroyed, Default::default()).err(),
        Some(WorkerError::Unavailable)
    );
}

#[test]
fn host_media_and_statistics_follow_service_placement() {
    let caller = thread::current().id();
    let (inbox, runtime_setup) = mpsc::channel();
    let (service_inbox, service_setup) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        setup: Some(Box::new(move |_, ctx| {
            inbox.send((thread::current().id(), ctx)).unwrap();
            Ok(())
        })),
        ..Default::default()
    }
    .with_service(
        "theme",
        ServiceWorkerOptions::setup(move |ctx| {
            service_inbox.send((thread::current().id(), ctx)).unwrap();
            Ok(Theme::default())
        }),
    );
    let mut bridge = create_shell_bridge(configured(options));
    assert_eq!(bridge.runtime_placement(), RuntimePlacement::Worker);
    let (kernel_id, kernel) = runtime_setup.try_recv().unwrap();
    let (service_id, service) = service_setup.try_recv().unwrap();
    assert_ne!(kernel_id, caller);
    assert_ne!(service_id, caller);
    assert_ne!(kernel_id, service_id);
    assert_eq!(bridge.runtime().list_services(), ["theme"]);
    for ctx in [kernel, service] {
        let (host, worker) = media_channel(1);
        bridge.attach_media_port(&ctx.name, "pcm", worker).unwrap();
        let receive = ctx.media_ports.try_recv().unwrap();
        assert_eq!(receive.name, "pcm");
        host.sender.send(vec![1, 2, 3]).unwrap();
        assert_eq!(receive.port.receiver.try_recv().unwrap(), [1, 2, 3]);
    }
    assert_eq!(
        bridge.attach_media_port("absent", "pcm", media_channel(1).0),
        Err(WorkerError::UnknownTarget("absent".into()))
    );
    let token = bridge.runtime_mut().register_session(entry()).unwrap();
    let mut replies = bridge
        .runtime_mut()
        .handle_bound_message(&token, &get("read"));
    until(|| {
        replies.extend(bridge.runtime_mut().drain_deliveries());
        !replies.is_empty()
    });
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0].message,
        json!({"type":"theme.get.result","id":"read","theme":theme()})
    );
    assert!(bridge.get_runtime_worker_stats().unwrap().messages >= 2);
    assert!(bridge.get_service_worker_stats()["theme"].messages >= 1);
    bridge
        .runtime()
        .sync_host_state(|runtime| runtime.unregister_service("theme"))
        .unwrap();
    until(|| bridge.get_service_worker_stats().is_empty());
    assert_eq!(
        bridge.attach_media_port("theme", "pcm", media_channel(1).0),
        Err(WorkerError::Unavailable)
    );
    bridge.runtime().terminate();
    assert_eq!(
        bridge.attach_media_port("runtime", "pcm", media_channel(1).0),
        Err(WorkerError::Unavailable)
    );
    assert!(bridge.get_runtime_worker_stats().is_none());

    let local = create_shell_bridge(Runtime::default());
    assert_eq!(local.get_runtime_worker_stats(), None);
    assert!(local.get_service_worker_stats().is_empty());
    assert_eq!(
        local.attach_media_port("runtime", "pcm", media_channel(1).0),
        Err(WorkerError::MediaRequiresWorker)
    );
}

#[test]
fn missing_revoke_acknowledgement_disconnects_every_registration() {
    let (release, teardown) = mpsc::channel();
    let mut runtime = Runtime::default();
    runtime.register_service(
        "theme",
        Theme {
            teardown: Some(teardown),
            ..Default::default()
        },
    );
    let mut worker = start_runtime_worker(
        runtime,
        RuntimeWorkerOptions {
            policy: RuntimeWorkerPolicy {
                revoke_deadline_ms: 20.0,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let token = worker.register_session(entry()).unwrap();
    assert!(!worker.destroy_bound_window(&token));
    assert!(!worker.is_available());
    release.send(()).unwrap();
    assert!(!worker.is_current(&token));
    assert!(worker.is_blocked(&entry().identity()));
    assert!(worker.has_permissions());
    assert!(worker.register_session(entry()).is_none());
    assert!(worker.drain_deliveries().is_empty());
    assert_eq!(
        worker.submit(&token, &get("lost")),
        Err(WorkerError::Unavailable)
    );
}

#[test]
fn a_full_return_queue_cannot_leak_an_incomplete_batch() {
    let mut runtime = Runtime::default();
    runtime.register_service(
        "theme",
        Theme {
            count: 4097,
            ..Default::default()
        },
    );
    let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
    let token = worker.register_session(entry()).unwrap();
    worker.submit(&token, &get("many")).unwrap();
    until(|| !worker.is_available());
    assert!(worker.drain_deliveries().is_empty());
}

#[test]
fn the_host_can_render_a_pending_prompt_without_blocking_the_worker() {
    use kehto_runtime::AdmissionProgress::{Complete, Prompt};
    use kehto_shell::AdmissionRuntime;

    let runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(PermissionAdapter::default()).unwrap()),
        ..Default::default()
    });
    let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
    let request = PermissionAdmissionRequest {
        available: vec!["theme".into()],
        required: vec!["theme".into()],
        ..Default::default()
    };
    let launch = |worker: &mut RuntimeWorker| {
        let Some(Prompt { ticket, prompt }) = worker.begin_document_admission(
            "tab",
            &entry().identity(),
            entry().permission_principal.unwrap(),
            &request,
        ) else {
            panic!("expected an approval prompt")
        };
        assert_eq!(prompt.missing[0].domain, "theme");
        ticket
    };
    let stale = launch(&mut worker);
    let next = launch(&mut worker);
    let yes = ApprovalAnswer::Allow(PermissionLifetime::Session);
    assert!(worker.answer_document_admission(stale, yes).is_none());
    assert!(worker.list_services().is_empty());
    let Some(Prompt { ticket, .. }) = worker.poll_document_admission(next) else {
        panic!("live prompt was cancelled")
    };
    let Some(Complete(proof)) = worker.answer_document_admission(ticket, yes) else {
        panic!("live prompt did not resolve")
    };
    let token = worker.register_admitted_session(entry(), &proof).unwrap();
    assert!(worker.is_current(&token));
}
