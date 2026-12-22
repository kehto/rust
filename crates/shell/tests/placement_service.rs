//! Native counterpart of kehto/web's service-placement.test.ts.

use kehto_runtime::{
    MessageCapabilities, RelayOperationPlan, RelayPlanningServiceHandler, ServiceDescriptor,
    ServiceHandler,
};
use kehto_shell::{
    ForwardedService, RuntimeWorkerPolicy, ServicePlacement, ServiceWorkerOptions, WorkerError,
    media_channel, start_service_worker, worker_placed_services,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct Echo {
    log: Option<Sender<String>>,
    media: Option<Receiver<kehto_shell::NamedMediaPort>>,
}

impl Echo {
    fn record(&self, event: String) {
        if let Some(log) = self.log.as_ref() {
            log.send(event).unwrap();
        }
    }
}

impl ServiceHandler for Echo {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("echo", "1")
    }

    fn message_capabilities(&self) -> MessageCapabilities {
        BTreeMap::from([("echo.ask".into(), None)])
    }

    fn push_capabilities(&self) -> MessageCapabilities {
        BTreeMap::from([("echo.changed".into(), None)])
    }

    fn handle_message(&mut self, window: &str, request: &Value, send: &mut dyn FnMut(Value)) {
        self.record(format!(
            "message:{window}:{}",
            request["type"].as_str().unwrap()
        ));
        if let Some(ports) = self.media.as_ref() {
            let item = ports.try_recv().unwrap();
            let bytes = item.port.receiver.try_recv().unwrap();
            item.port.sender.try_send(bytes).unwrap();
            send(json!({"type":"echo.result","channel":item.name}));
        } else {
            send(json!({"type":"echo.result","id":request["id"]}));
        }
    }

    fn on_permission_denied(
        &mut self,
        _: &str,
        message: &Value,
        reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        send(json!({"type":"echo.result","id":message["id"], "error":reason}));
    }

    fn on_permission_revoked(&mut self, window: &str) {
        self.record(format!("revoked:{window}"));
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.record(format!("destroyed:{window}"));
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        self.record(format!("cap:{window}:{}", capability.unwrap()));
    }

    fn on_unregistered(&mut self) {
        self.record("detached".into());
    }
}

fn echo(options: ServiceWorkerOptions, cap: usize) -> ForwardedService {
    start_service_worker(
        "echo",
        options,
        RuntimeWorkerPolicy {
            max_pending_service_requests: cap,
            ..Default::default()
        },
    )
    .unwrap()
}

fn ask(worker: &mut ForwardedService, window: &str, id: &str) {
    worker.handle_message(window, &json!({"type":"echo.ask","id":id}), &mut |_| {
        panic!("a forwarded service cannot reply on the host's call stack");
    });
}

fn drain(worker: &mut ForwardedService) -> Vec<(String, Value)> {
    let mut replies = Vec::new();
    worker.drain_messages(&mut |window, reply| replies.push((window.into(), reply)));
    replies
}

#[test]
fn validates_each_placement_before_setup() {
    let runtime_only = BTreeMap::from([("echo".into(), ServicePlacement::Runtime)]);
    let placement = BTreeMap::from([("echo".into(), ServicePlacement::Worker)]);
    let workers = BTreeMap::from([("echo".into(), ServiceWorkerOptions::new(Echo::default()))]);
    let validate =
        |registered: &[String], configured: &BTreeMap<String, ServiceWorkerOptions>, in_worker| {
            worker_placed_services(registered, &placement, configured, in_worker)
        };
    assert!(
        worker_placed_services(&[], &runtime_only, &workers, false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        validate(&[], &workers, false),
        Err(WorkerError::RequiresWorker("echo".into()))
    );
    assert_eq!(
        validate(&[], &BTreeMap::new(), true),
        Err(WorkerError::MissingWorker("echo".into()))
    );
    assert_eq!(
        validate(&["echo".into()], &workers, true),
        Err(WorkerError::Conflict("echo".into()))
    );
    assert_eq!(validate(&[], &workers, true).unwrap(), ["echo"]);
}

#[test]
fn startup_errors_and_deadlines_fail_closed() {
    let fail = ServiceWorkerOptions::setup(|_| Err::<Echo, _>("offline".to_owned()));
    assert_eq!(
        start_service_worker("echo", fail, Default::default()).err(),
        Some(WorkerError::SetupFailed("offline".into()))
    );
    let bad_name = ServiceWorkerOptions::new(Echo::default());
    assert!(matches!(
        start_service_worker("bad\0name", bad_name, Default::default()),
        Err(WorkerError::SetupFailed(_))
    ));
    let (release, hold) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let stalled = ServiceWorkerOptions::setup(move |_| {
        hold.recv().unwrap();
        done.send(()).unwrap();
        Ok(Echo::default())
    });
    let policy = RuntimeWorkerPolicy {
        service_start_timeout_ms: 10.0,
        ..Default::default()
    };
    assert_eq!(
        start_service_worker("echo", stalled, policy).err(),
        Some(WorkerError::Timeout(10))
    );
    release.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[test]
fn ordered_retirement_and_reused_window_drop_old_output() {
    let (tx, rx) = mpsc::channel();
    let mut worker = echo(
        ServiceWorkerOptions::new(Echo {
            log: Some(tx),
            media: None,
        }),
        1,
    );
    assert_eq!(worker.descriptor().name, "echo");
    assert_eq!(worker.message_capabilities().get("echo.ask"), Some(&None));
    assert_eq!(worker.push_capabilities().get("echo.changed"), Some(&None));
    ask(&mut worker, "w1", "a");
    worker.on_permission_revoked("w1");
    worker.on_capability_revoked("w1", Some("theme:read"));
    worker.on_window_destroyed("w1");
    ask(&mut worker, "w1", "b");
    worker.on_unregistered();
    ask(&mut worker, "w1", "c");
    worker.flush().unwrap();
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        [
            "message:w1:echo.ask",
            "revoked:w1",
            "cap:w1:theme:read",
            "destroyed:w1",
            "message:w1:echo.ask",
            "detached",
            "message:w1:echo.ask"
        ]
    );
    assert_eq!(
        drain(&mut worker),
        [("w1".into(), json!({"type":"echo.result","id":"c"}))]
    );
    assert!(worker.stats().messages >= 7);
    let stats = worker.stats();
    assert!(stats.uptime_ms >= stats.busy_ms);
}

#[test]
fn evicted_ordinary_routes_fall_back_only_within_the_original_window() {
    let mut worker = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    ask(&mut worker, "w1", "a");
    ask(&mut worker, "w2", "b");
    ask(&mut worker, "w1", "c");
    worker.on_permission_denied(
        "w2",
        &json!({"type":"echo.ask","id":"d"}),
        "not allowed",
        &mut |_| panic!(),
    );
    worker.flush().unwrap();
    assert_eq!(worker.route_counts(), (1, 0));
    assert_eq!(
        drain(&mut worker),
        [
            ("w1".into(), json!({"type":"echo.result","id":"a"})),
            ("w2".into(), json!({"type":"echo.result","id":"b"})),
            ("w1".into(), json!({"type":"echo.result","id":"c"})),
            (
                "w2".into(),
                json!({"type":"echo.result","id":"d","error":"not allowed"})
            ),
        ]
    );
}

#[test]
fn named_media_ports_are_queued_until_the_worker_reads_them() {
    let main_thread = thread::current().id();
    let mut worker = echo(
        ServiceWorkerOptions::setup(move |setup| {
            assert_ne!(thread::current().id(), main_thread);
            assert_eq!(setup.name, "echo");
            assert_eq!(setup.policy.max_pending_service_requests, 4);
            Ok(Echo {
                media: Some(setup.media_ports),
                log: None,
            })
        }),
        4,
    );
    let (producer, consumer) = media_channel(1);
    producer.sender.try_send(vec![3, 4, 5]).unwrap();
    worker.attach_media_port("pcm", consumer).unwrap();
    ask(&mut worker, "w", "a");
    worker.flush().unwrap();
    assert_eq!(producer.receiver.try_recv().unwrap(), [3, 4, 5]);
    assert_eq!(drain(&mut worker)[0].1["channel"], "pcm");
    for _ in 0..32 {
        worker.attach_media_port("pcm", media_channel(1).0).unwrap();
    }
    assert_eq!(
        worker.attach_media_port("pcm", media_channel(1).0),
        Err(WorkerError::QueueFull)
    );
    let detached = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    assert_eq!(
        detached.attach_media_port("pcm", media_channel(1).0),
        Err(WorkerError::Unavailable)
    );
}

#[test]
fn failed_worker_ends_each_live_execution_only_once() {
    let mut worker = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    let plan = RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: Vec::new(),
        local_only: true,
    };
    let messages = [
        json!({"type":"relay.subscribe","id":"s","subId":"sub","filters":[]}),
        json!({"type":"relay.publish","id":"p"}),
        json!({"type":"relay.publishEncrypted","id":"e"}),
    ];
    for message in &messages {
        worker.execute_relay_operation(
            "w",
            message,
            &plan,
            &kehto_runtime::ApprovalSignal::default(),
            &mut |_| panic!(),
        );
    }
    worker.fail();
    worker.fail();
    let failures = drain(&mut worker);
    assert_eq!(failures.len(), 3);
    for msg in &messages {
        let reply = kehto_shell::relay_execution_failure(msg, "relay service unavailable").unwrap();
        assert!(failures.contains(&("w".into(), reply)));
    }
    assert!(drain(&mut worker).is_empty());
    assert_eq!(worker.route_counts(), (0, 0));
    assert_eq!(
        worker.plan_relay_operation("w", &messages[0]),
        Err("relay service unavailable".into())
    );
    let mut output = Vec::new();
    worker.execute_relay_operation(
        "w",
        &messages[0],
        &plan,
        &kehto_runtime::ApprovalSignal::default(),
        &mut |m| output.push(m),
    );
    assert_eq!(
        output,
        [json!({"type":"relay.closed","subId":"sub","reason":"relay service unavailable"})]
    );
    ask(&mut worker, "w", "unknown");
    worker.on_window_destroyed("w");
    assert_eq!(worker.flush(), Err(WorkerError::Unavailable));
}

#[test]
fn broken_startup_channels_do_not_establish_a_service() {
    for timeout in [0.0, 1000.0] {
        let options = ServiceWorkerOptions::setup(|_| -> Result<Echo, String> {
            panic!("test a crashed worker setup")
        });
        let result = start_service_worker(
            "echo",
            options,
            RuntimeWorkerPolicy {
                service_start_timeout_ms: timeout,
                ..Default::default()
            },
        );
        assert_eq!(result.err(), Some(WorkerError::Unavailable));
    }
    let io = std::io::Error::other("OS refused to create a thread");
    assert_eq!(
        WorkerError::from(io),
        WorkerError::SetupFailed("OS refused to create a thread".into())
    );
}

struct Saturate {
    started: Sender<()>,
    resume: Receiver<()>,
}

impl ServiceHandler for Saturate {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("echo", "1")
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        self.started.send(()).unwrap();
        self.resume.recv().unwrap();
        for _ in 0..message["count"].as_u64().unwrap() {
            send(json!({"type":"echo.result"}));
        }
    }
}

fn saturated() -> (ForwardedService, Receiver<()>, Sender<()>) {
    let (started, seen) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    (
        echo(ServiceWorkerOptions::new(Saturate { started, resume }), 1),
        seen,
        release,
    )
}

#[test]
fn saturated_input_does_not_block_control_or_admit_more_work() {
    let (mut worker, seen, release) = saturated();
    worker.handle_message(
        "w",
        &json!({"type":"echo.ask","count":1}),
        &mut |_| panic!(),
    );
    seen.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(drain(&mut worker).is_empty());
    assert!(drain(&mut worker).is_empty());
    for _ in 0..4096 {
        worker.on_window_destroyed("retired");
    }
    assert!(!worker.is_available());
    release.send(()).unwrap();
    assert!(drain(&mut worker).is_empty());
}

#[test]
fn a_full_return_channel_does_not_silently_truncate_a_stream() {
    let (mut worker, seen, release) = saturated();
    worker.handle_message(
        "w",
        &json!({"type":"echo.ask","count":4097}),
        &mut |_| panic!(),
    );
    seen.recv_timeout(Duration::from_secs(2)).unwrap();
    release.send(()).unwrap();
    // A lost reply poisons the link before any queued command can run.
    assert_eq!(worker.flush(), Err(WorkerError::Unavailable));
    assert!(!worker.is_available());
    assert!(drain(&mut worker).is_empty());
}

#[test]
fn an_unplanned_request_does_not_gain_an_execution_route() {
    let mut service = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    let msg = json!({"type":"relay.subscribe","id":"a","subId":"s","filters":[]});
    assert!(service.relay_planner().is_none());
    assert_eq!(
        service.plan_relay_operation("w", &msg),
        Err("relay service unavailable".into())
    );
    let mut poll = service.plan_relay_operation_async("w", &msg).unwrap();
    service.handle_message("w", &msg, &mut |_| panic!());
    service.flush().unwrap();
    assert_eq!(poll(), Some(Err("relay service unavailable".into())));
    assert_eq!(service.route_counts(), (1, 0));
    assert_eq!(
        drain(&mut service),
        [("w".into(), json!({"type":"echo.result","id":"a"}))]
    );
}

struct Capture(Sender<kehto_runtime::ServiceRuntimeContext>);
impl ServiceHandler for Capture {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("echo", "1")
    }
    fn on_registered(&mut self, context: kehto_runtime::ServiceRuntimeContext) {
        self.0.send(context).unwrap();
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
}

#[test]
fn attached_services_require_a_live_endpoint_for_dispatch_and_reply() {
    let (capture, context) = mpsc::channel();
    let mut runtime = kehto_runtime::Runtime::default();
    runtime.register_service("echo", Capture(capture));
    let entry =
        kehto_runtime::SessionEntry::new("active", "chat", "a".repeat(64)).with_domains(["echo"]);
    runtime.register_session(entry.clone());
    let (log, seen) = mpsc::channel();
    let mut worker = echo(
        ServiceWorkerOptions::new(Echo {
            log: Some(log),
            media: None,
        }),
        3,
    );
    worker.on_registered(context.recv_timeout(Duration::from_secs(2)).unwrap());
    ask(&mut worker, "unknown", "a");
    ask(&mut worker, "active", "b");
    worker.flush().unwrap();
    assert_eq!(
        seen.try_iter().collect::<Vec<_>>(),
        ["message:active:echo.ask"]
    );
    runtime.register_session(entry);
    assert!(drain(&mut worker).is_empty());
    ask(&mut worker, "active", "c");
    worker.flush().unwrap();
    assert!(drain(&mut worker).is_empty());
    assert_eq!(
        runtime.drain_deliveries()[0].message,
        json!({"type":"echo.result","id":"c"})
    );
}

#[derive(Default)]
struct PolledEcho(Option<String>);
impl ServiceHandler for PolledEcho {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("echo", "1")
    }
    fn handle_message(&mut self, window: &str, _: &Value, _: &mut dyn FnMut(Value)) {
        self.0 = Some(window.into());
    }
    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        if let Some(window) = self.0.take() {
            send(&window, json!({"type":"echo.changed"}));
        }
    }
}

#[test]
fn polled_pushes_only_reach_the_original_recipient() {
    let (capture, context) = mpsc::channel();
    let mut runtime = kehto_runtime::Runtime::default();
    runtime.register_service("echo", Capture(capture));
    let entry =
        kehto_runtime::SessionEntry::new("active", "chat", "a".repeat(64)).with_domains(["echo"]);
    runtime.register_session(entry.clone());
    let mut worker = echo(ServiceWorkerOptions::new(PolledEcho::default()), 3);
    worker.on_registered(context.recv_timeout(Duration::from_secs(2)).unwrap());
    ask(&mut worker, "active", "a");
    worker.flush().unwrap();
    runtime.register_session(entry);
    assert!(drain(&mut worker).is_empty());
    ask(&mut worker, "active", "b");
    worker.flush().unwrap();
    worker.on_capability_revoked("active", Some("theme:read"));
    assert_eq!(
        drain(&mut worker),
        [("active".into(), json!({"type":"echo.changed"}))]
    );
}

#[test]
fn closing_a_relay_is_control_traffic_even_if_the_backend_replies() {
    let mut worker = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    ask(&mut worker, "w", "original");
    worker.handle_message(
        "w",
        &json!({"type":"relay.close","id":"close","subId":"s"}),
        &mut |_| panic!(),
    );
    worker.flush().unwrap();
    assert_eq!(
        drain(&mut worker),
        [("w".into(), json!({"type":"echo.result","id":"original"}))]
    );
}

#[test]
fn fallback_cannot_cross_an_attachment_or_a_replaced_endpoint() {
    let (capture, context) = mpsc::channel();
    let mut runtime = kehto_runtime::Runtime::default();
    runtime.register_service("echo", Capture(capture));
    let entry =
        kehto_runtime::SessionEntry::new("tab", "chat", "a".repeat(64)).with_domains(["echo"]);
    runtime.register_session(entry.clone());
    let mut worker = echo(ServiceWorkerOptions::new(Echo::default()), 1);
    ask(&mut worker, "tab", "before-attachment");
    worker.on_registered(context.recv_timeout(Duration::from_secs(2)).unwrap());
    ask(&mut worker, "tab", "before-replacement");
    worker.flush().unwrap();
    runtime.register_session(entry);
    ask(&mut worker, "tab", "current");
    worker.flush().unwrap();
    assert!(drain(&mut worker).is_empty());
    let replies = runtime.drain_deliveries();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].message["id"], "current");
}
