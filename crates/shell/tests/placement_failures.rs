//! Native counterpart to kehto/web's runtime-worker-placement.test.ts.
//! NAP-STORAGE PR 3 at 4f4cf0c and NAP-THEME at 005a70f supply wire requests.
//! Failure callbacks are private host diagnostics outside those protocols.

use kehto_runtime::{
    Runtime, RuntimeAdapter, ServiceDescriptor, ServiceHandler, SessionEntry, StatePersistence,
};
use kehto_shell::{
    ACL_STORAGE_KEY, MANIFEST_STORAGE_KEY, PersistenceOperation,
    RUNTIME_WORKER_PERSIST_FAILED_WARNING_ID, RuntimeWorkerOptions,
    SERVICE_WORKER_FAILED_WARNING_ID, ServiceWorkerOptions, ShellRuntime, WorkerError, adapt_hooks,
    start_runtime_worker,
};
use serde_json::{Value, json};
use std::io;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
struct Store {
    writable: Arc<AtomicBool>,
}

impl StatePersistence for Store {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        if key.ends_with("failed-read") {
            return Err(io::Error::other("private read error"));
        }
        Ok(None)
    }

    fn set(&mut self, _: &str, _: &str) -> io::Result<()> {
        if self.writable.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(io::Error::other("storage full"))
        }
    }

    fn remove(&mut self, key: &str) -> io::Result<()> {
        self.set(key, "")
    }

    fn keys(&self, _: &str) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

fn entry() -> SessionEntry {
    SessionEntry::new("tab", "chat", "a".repeat(64))
        .with_domains(["storage", "theme"])
        .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64)))
}

fn failed_setup() -> ServiceWorkerOptions {
    ServiceWorkerOptions::setup(|_| Err::<Crash, _>("service unavailable".into()))
}

#[test]
fn failed_writes_and_service_startup_match_the_web_host() {
    let web: Value = serde_json::from_str(include_str!("placement-vectors.json")).unwrap();
    let (persist, writes) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        on_persist_error: Some(Arc::new(move |failure| persist.send(failure).unwrap())),
        ..Default::default()
    };
    let runtime = Runtime::new(adapt_hooks(RuntimeAdapter::default(), Store::default()));
    let worker = start_runtime_worker(runtime, options).unwrap();
    worker
        .sync_host_state(|runtime| {
            assert!(!runtime.persist_acl());
            assert!(runtime.manifest_cache.clear().is_err());
        })
        .unwrap();
    worker.terminate();
    assert_eq!(
        json!(writes.iter().collect::<Vec<_>>()),
        web["callbacks"]["persisted"]
    );

    let (stopped, failures) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        on_service_worker_failed: Some(Arc::new(move |failure| stopped.send(failure).unwrap())),
        ..Default::default()
    }
    .with_service("theme", failed_setup());
    assert_eq!(
        start_runtime_worker(Runtime::default(), options).err(),
        Some(WorkerError::SetupFailed("service unavailable".into()))
    );
    assert_eq!(
        json!(failures.iter().collect::<Vec<_>>()),
        web["callbacks"]["stopped"]
    );
}

#[test]
fn only_backend_write_errors_reach_the_host_and_the_next_write_can_succeed() {
    let store = Store::default();
    let runtime = Runtime::new(adapt_hooks(RuntimeAdapter::default(), store.clone()));
    let (report, writes) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        on_persist_error: Some(Arc::new(move |failure| {
            report.send(failure).unwrap();
            panic!("a broken host observer must not change the backend result");
        })),
        ..Default::default()
    };
    let mut worker = start_runtime_worker(runtime, options).unwrap();
    let token = worker.register_session(entry()).unwrap();
    let set = json!({"type":"storage.set","id":"b2","key":"theme","value":"light"});
    let remove = json!({"type":"storage.remove","id":"c3","key":"theme"});
    let get = json!({"type":"storage.get","id":"a1","key":"failed-read"});
    for msg in [&get, &set, &set, &remove] {
        let replies = worker.handle_bound_message(&token, msg);
        assert_eq!(replies.len(), 1);
        assert_eq!(
            replies[0].message,
            json!({
                "type": format!("{}.result",msg["type"].as_str().unwrap()),
                "id":msg["id"],"error":"storage unavailable",
            })
        );
    }
    let failures = writes.try_iter().collect::<Vec<_>>();
    assert_eq!(failures.len(), 3);
    assert_eq!(failures[0], failures[1]);
    assert_eq!(failures[0].op, PersistenceOperation::Set);
    assert_eq!(failures[2].op, PersistenceOperation::Remove);
    for failure in failures {
        assert_eq!(failure.error, "storage full");
        assert!(failure.key.starts_with("napplet-state:"));
        assert!(failure.key.contains(&"b".repeat(64)));
        assert!(failure.key.ends_with(":shared:theme"));
    }
    store.writable.store(true, Ordering::Release);
    assert_eq!(
        worker.handle_bound_message(&token, &set)[0].message["ok"],
        true
    );
    worker
        .sync_host_state(|runtime| runtime.set_state_quota(&entry().identity(), 1).unwrap())
        .unwrap();
    let quota = &worker.handle_bound_message(&token, &set)[0].message;
    assert!(quota["error"].as_str().unwrap().contains("quota exceeded"));
    assert!(writes.try_recv().is_err());

    store.writable.store(false, Ordering::Release);
    worker.destroy();
    assert_eq!(
        writes.iter().map(|failure| failure.key).collect::<Vec<_>>(),
        [MANIFEST_STORAGE_KEY, ACL_STORAGE_KEY]
    );
    assert!(!worker.is_available());
}

#[derive(Default)]
struct Crash {
    pause: Option<(Sender<()>, Receiver<()>)>,
    overflow: bool,
}

impl ServiceHandler for Crash {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1")
    }

    fn handle_message(&mut self, _: &str, _: &Value, send: &mut dyn FnMut(Value)) {
        if let Some((started, wait)) = self.pause.take() {
            started.send(()).unwrap();
            wait.recv_timeout(WAIT).unwrap();
        }
        if self.overflow {
            for _ in 0..4097 {
                send(json!({"type":"theme.get.result","id":"read"}));
            }
        } else {
            panic!("sensitive service payload");
        }
    }
}

#[test]
fn service_panic_and_overflow_notify_once_without_waiting_for_another_request() {
    for overflow in [true, false] {
        let (report, failures) = mpsc::channel();
        let (wake, pending) = mpsc::channel();
        let (started, seen) = mpsc::channel();
        let (release, pause) = mpsc::channel();
        let options = RuntimeWorkerOptions {
            on_service_worker_failed: Some(Arc::new(move |failure| {
                report.send(failure).unwrap();
                panic!("an observer cannot suppress the delivery wake");
            })),
            on_deliveries_pending: Some(Arc::new(move || {
                let _ = wake.send(());
            })),
            ..Default::default()
        }
        .with_service(
            "theme",
            ServiceWorkerOptions::new(Crash {
                overflow,
                pause: Some((started, pause)),
            }),
        )
        .with_service("healthy", ServiceWorkerOptions::new(Crash::default()));
        let mut worker = start_runtime_worker(Runtime::default(), options).unwrap();
        let token = worker.register_session(entry()).unwrap();
        let request = json!({"type":"theme.get","id":"read"});
        assert!(worker.handle_bound_message(&token, &request).is_empty());
        // The first dispatch drains immediately available replies. Release
        // the producer afterwards so all 4,097 sends share a single budget.
        seen.recv_timeout(WAIT).unwrap();
        release.send(()).unwrap();
        let failure = failures.recv_timeout(WAIT).unwrap();
        assert_eq!(failure.name, "theme");
        assert!(failure.detail.contains(if overflow {
            "queue is full"
        } else {
            "stopped unexpectedly"
        }));
        assert!(!failure.detail.contains("sensitive"));
        pending.recv_timeout(WAIT).unwrap();
        assert_eq!(
            worker
                .get_service_worker_stats()
                .into_keys()
                .collect::<Vec<_>>(),
            ["healthy"]
        );
        assert!(worker.is_current(&token));
        assert!(worker.drain_deliveries().is_empty());
        assert!(worker.handle_bound_message(&token, &request).is_empty());
        assert!(worker.drain_deliveries().is_empty());
        worker.destroy();
        assert_eq!(failures.try_recv(), Err(TryRecvError::Disconnected));
    }
}

#[test]
fn observers_are_released_even_if_a_service_call_is_still_in_progress() {
    for unregister in [true, false] {
        let (started, seen) = mpsc::channel();
        let (resume, pause) = mpsc::channel();
        let (report, failures) = mpsc::channel();
        let options = RuntimeWorkerOptions {
            on_service_worker_failed: Some(Arc::new(move |failure| {
                let _ = report.send(failure);
            })),
            ..Default::default()
        }
        .with_service(
            "theme",
            ServiceWorkerOptions::new(Crash {
                pause: Some((started, pause)),
                ..Default::default()
            }),
        );
        let mut worker = start_runtime_worker(Runtime::default(), options).unwrap();
        let token = worker.register_session(entry()).unwrap();
        worker.handle_bound_message(&token, &json!({"type":"theme.get","id":"read"}));
        seen.recv_timeout(WAIT).unwrap();
        if unregister {
            worker
                .sync_host_state(|runtime| runtime.unregister_service("theme"))
                .unwrap();
            resume.send(()).unwrap();
            assert!(worker.is_current(&token));
            worker.destroy();
        } else {
            worker.terminate();
            resume.send(()).unwrap();
        }
        assert_eq!(failures.try_recv(), Err(TryRecvError::Disconnected));
    }
}

#[test]
fn a_panicking_factory_reports_its_failed_link_without_exposing_the_payload() {
    let (report, failures) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        on_service_worker_failed: Some(Arc::new(move |failure| report.send(failure).unwrap())),
        ..Default::default()
    }
    .with_service(
        "theme",
        ServiceWorkerOptions::setup(|_| -> Result<Crash, String> {
            panic!("private context");
        }),
    );
    assert_eq!(
        start_runtime_worker(Runtime::default(), options).err(),
        Some(WorkerError::Unavailable)
    );
    let failure = failures.recv_timeout(WAIT).unwrap();
    assert_eq!(failure.name, "theme");
    assert!(failure.detail.contains("worker unavailable"));
    assert!(!failure.detail.contains("private"));
    assert_eq!(failures.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn native_fallback_warnings_are_bounded_and_private() {
    const FLAG: &str = "KEHTO_TEST_WORKER_STDERR";
    if std::env::var_os(FLAG).is_some() {
        let runtime = Runtime::new(adapt_hooks(RuntimeAdapter::default(), Store::default()));
        let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
        assert!(!worker.sync_host_state(Runtime::persist_acl).unwrap());
        assert!(!worker.sync_host_state(Runtime::persist_acl).unwrap());
        worker.destroy();
        let options = RuntimeWorkerOptions::default().with_service("theme", failed_setup());
        assert!(start_runtime_worker(Runtime::default(), options).is_err());
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "native_fallback_warnings_are_bounded_and_private",
            "--nocapture",
        ])
        .env(FLAG, "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    for id in [
        RUNTIME_WORKER_PERSIST_FAILED_WARNING_ID,
        SERVICE_WORKER_FAILED_WARNING_ID,
    ] {
        assert_eq!(stderr.matches(id).count(), 1, "{stderr}");
    }
    assert!(!stderr.contains("storage full"));
    assert!(!stderr.contains(ACL_STORAGE_KEY));
    assert!(!stderr.contains(MANIFEST_STORAGE_KEY));
}

#[test]
fn a_timed_out_runtime_skips_services_and_suppresses_late_write_reports() {
    let (release, pause) = mpsc::channel();
    let (notify, failures) = mpsc::channel();
    let (write, writes) = mpsc::channel();
    let (started, services) = mpsc::channel();
    let (completed, setup) = mpsc::channel();
    let options = RuntimeWorkerOptions {
        policy: kehto_shell::RuntimeWorkerPolicy {
            service_start_timeout_ms: 10.0,
            ..Default::default()
        },
        setup: Some(Box::new(move |runtime, _| {
            // Wait for the host to observe the timeout before the write.
            pause.recv_timeout(WAIT).unwrap();
            completed.send(runtime.persist_acl()).unwrap();
            Ok(())
        })),
        on_persist_error: Some(Arc::new(move |failure| {
            let _ = write.send(failure);
        })),
        on_service_worker_failed: Some(Arc::new(move |failure| {
            let _ = notify.send(failure);
        })),
        ..Default::default()
    }
    .with_service(
        "theme",
        ServiceWorkerOptions::setup(move |_| {
            started.send(()).unwrap();
            Ok(Crash::default())
        }),
    );
    let runtime = Runtime::new(adapt_hooks(RuntimeAdapter::default(), Store::default()));
    assert_eq!(
        start_runtime_worker(runtime, options).err(),
        Some(WorkerError::Timeout(10))
    );
    assert_eq!(failures.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(writes.try_recv(), Err(TryRecvError::Disconnected));
    release.send(()).unwrap();
    assert!(!setup.recv_timeout(WAIT).unwrap());
    assert_eq!(
        services.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}
