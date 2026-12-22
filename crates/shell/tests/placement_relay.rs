//! Relay execution lifetimes across asynchronous worker planning and cancellation.

use kehto_shell::{
    ApprovalSignal, ForwardedService, RelayOperationPlan, RelayPlanningServiceHandler,
    RuntimeWorkerPolicy, ServiceDescriptor, ServiceHandler, ServiceWorkerOptions,
    is_relay_planning_service_handler, start_service_worker,
};
use serde_json::{Value, json};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Relay {
    started: Option<Sender<String>>,
    executed: Option<Sender<ApprovalSignal>>,
    cancel_before_reply: bool,
    withdraw: Option<Arc<AtomicBool>>,
    withdraw_during_plan: bool,
    pause: Option<Receiver<()>>,
    pending: Vec<(String, Value)>,
}

fn plan() -> RelayOperationPlan {
    RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: Vec::new(),
        local_only: true,
    }
}

impl ServiceHandler for Relay {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        assert_eq!(message["type"], "relay.close");
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        if self
            .withdraw
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return None;
        }
        Some(self)
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for (window, response) in self.pending.drain(..) {
            send(&window, response);
        }
    }
}

impl RelayPlanningServiceHandler for Relay {
    fn plan_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
    ) -> Result<RelayOperationPlan, String> {
        let sub = message["subId"].as_str().unwrap();
        if let Some(started) = &self.started {
            started.send(sub.into()).unwrap();
        }
        if let Some(pause) = self.pause.take() {
            pause.recv().unwrap();
        }
        if self.withdraw_during_plan {
            self.withdraw
                .as_ref()
                .unwrap()
                .store(true, Ordering::Release);
        }
        Ok(plan())
    }

    fn execute_relay_operation(
        &mut self,
        window: &str,
        message: &Value,
        _plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        assert!(!signal.aborted());
        if let Some(executed) = &self.executed {
            executed.send(signal.clone()).unwrap();
        }
        if self.cancel_before_reply {
            signal.cancel();
        }
        match message["type"].as_str().unwrap() {
            "relay.subscribe" => {
                let sub = &message["subId"];
                // No response may escape its originating subscription or be
                // misdirected to the owner of another subId.
                send(json!({"type":"relay.eose","subId":"unrelated"}));
                send(json!({"type":"echo.bad"}));
                send(json!({"type":null}));
                send(json!({"type":"relay.event"}));
                send(json!({"type":"relay.publish.result"}));
                send(json!({"type":"relay.publishEncrypted.result"}));
                send(json!({"type":"relay.eose","subId":sub}));
                self.pending.push((
                    window.into(),
                    json!({"type":"relay.closed","subId":sub,"reason":"backend closed"}),
                ));
            }
            operation => {
                let output =
                    json!({"type":format!("{operation}.result"),"id":message["id"],"ok":true});
                send(output.clone());
                send(output);
            }
        }
    }
}

fn worker(relay: Relay, timeout: f64) -> ForwardedService {
    start_service_worker(
        "relay",
        ServiceWorkerOptions::new(relay),
        RuntimeWorkerPolicy {
            max_pending_service_requests: 2,
            service_plan_timeout_ms: timeout,
            ..Default::default()
        },
    )
    .unwrap()
}

fn sub(id: &str) -> Value {
    json!({"type":"relay.subscribe","id":format!("open-{id}"),"subId":id,"filters":[{"kinds":[1]}]})
}

fn run(worker: &mut ForwardedService, window: &str, msg: &Value) {
    worker.execute_relay_operation(
        window,
        msg,
        &plan(),
        &ApprovalSignal::default(),
        &mut |_| panic!(),
    );
}

fn collect(worker: &mut ForwardedService) -> Vec<(String, Value)> {
    worker.flush().unwrap();
    let mut replies = Vec::new();
    worker.drain_messages(&mut |window, reply| replies.push((window.into(), reply)));
    replies
}

#[test]
fn live_subscription_survives_close_pressure_and_cannot_cross_windows() {
    let mut worker = worker(Relay::default(), 0.0);
    run(&mut worker, "w1", &sub("fire"));
    run(&mut worker, "w2", &sub("fire"));
    for i in 0..10 {
        worker.handle_message(
            "w1",
            &json!({"type":"relay.close","id":format!("close-{i}"),"subId":format!("probe-{i}")}),
            &mut |_| panic!(),
        );
    }
    assert_eq!(worker.route_counts(), (2, 2));
    worker.handle_message(
        "w2",
        &json!({"type":"relay.close","subId":"fire","id":"close-fire"}),
        &mut |_| panic!(),
    );
    assert_eq!(worker.route_counts(), (2, 1));
    assert_eq!(
        collect(&mut worker),
        [
            ("w1".into(), json!({"type":"relay.eose","subId":"fire"})),
            (
                "w1".into(),
                json!({"type":"relay.closed","subId":"fire","reason":"backend closed"})
            ),
        ]
    );
    assert_eq!(worker.route_counts(), (2, 0));
}

#[test]
fn replaced_execution_cannot_receive_an_older_reply() {
    let mut worker = worker(Relay::default(), 0.0);
    run(&mut worker, "w", &sub("notes"));
    worker.flush().unwrap();
    run(&mut worker, "w", &sub("notes"));
    assert_eq!(
        collect(&mut worker),
        [
            ("w".into(), json!({"type":"relay.eose","subId":"notes"})),
            (
                "w".into(),
                json!({"type":"relay.closed","subId":"notes","reason":"backend closed"})
            ),
        ]
    );
}

#[test]
fn publication_routes_end_on_the_first_result() {
    let mut worker = worker(Relay::default(), 500.0);
    let mut expected = Vec::new();
    for operation in ["relay.publish", "relay.publishEncrypted"] {
        run(&mut worker, "w", &json!({"type":operation,"id":"p"}));
        expected.push((
            "w".into(),
            json!({"type":format!("{operation}.result"), "id":"p", "ok":true}),
        ));
    }
    assert_eq!(collect(&mut worker), expected);
    assert_eq!(worker.route_counts(), (0, 0));
}

fn paused(timeout: f64) -> (ForwardedService, Receiver<String>, Sender<()>) {
    let (release, pause) = mpsc::channel();
    let (started, seen) = mpsc::channel();
    (
        worker(
            Relay {
                started: Some(started),
                pause: Some(pause),
                ..Default::default()
            },
            timeout,
        ),
        seen,
        release,
    )
}

#[test]
fn pending_plans_can_be_cancelled_before_the_worker_dequeues_them() {
    let (mut worker, seen, release) = paused(0.0);
    let mut first = worker
        .plan_relay_operation_async("w", &sub("first"))
        .unwrap();
    assert_eq!(seen.recv_timeout(Duration::from_secs(2)).unwrap(), "first");
    assert!(first().is_none());
    let second = worker
        .plan_relay_operation_async("w", &sub("second"))
        .unwrap();
    drop(second);
    release.send(()).unwrap();
    worker.flush().unwrap();
    assert_eq!(first(), Some(Ok(plan())));
    assert!(seen.try_recv().is_err());
    assert_eq!(worker.plan_relay_operation("w", &sub("direct")), Ok(plan()));
    assert_eq!(seen.try_recv().unwrap(), "direct");
}

#[test]
fn elapsed_plan_and_closed_link_report_transport_failure() {
    let (mut worker, seen, release) = paused(150.0);
    let mut first = worker
        .plan_relay_operation_async("w", &sub("first"))
        .unwrap();
    seen.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut queued = worker
        .plan_relay_operation_async("w", &sub("queued"))
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(outcome) = queued() {
            assert_eq!(outcome, Err("relay service unavailable".into()));
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::park_timeout(Duration::from_millis(1));
    }
    assert_eq!(first(), Some(Err("relay service unavailable".into())));
    release.send(()).unwrap();
    worker.flush().unwrap();
    assert!(seen.try_recv().is_err());
    assert_eq!(queued(), Some(Err("relay service unavailable".into())));
    assert_eq!(first(), Some(Err("relay service unavailable".into())));
    worker.fail();
    let mut closed = worker
        .plan_relay_operation_async("w", &sub("third"))
        .unwrap();
    assert_eq!(closed(), Some(Err("relay service unavailable".into())));
}

#[test]
fn selective_revocation_only_ends_executions_using_that_capability() {
    let mut worker = worker(Relay::default(), 0.0);
    for id in ["one", "two"] {
        run(&mut worker, id, &sub("notes"));
        run(&mut worker, id, &json!({"type":"relay.publish","id":"p"}));
    }
    worker.on_capability_revoked("one", Some("theme:read"));
    assert_eq!(worker.route_counts(), (0, 4));
    worker.on_capability_revoked("one", Some("relay:read"));
    worker.on_capability_revoked("two", Some("relay:write"));
    assert_eq!(worker.route_counts(), (0, 2));
    assert_eq!(
        collect(&mut worker),
        [
            (
                "one".into(),
                json!({"type":"relay.publish.result","id":"p","ok":true})
            ),
            ("two".into(), json!({"type":"relay.eose","subId":"notes"})),
            (
                "two".into(),
                json!({"type":"relay.closed","subId":"notes","reason":"backend closed"})
            ),
        ]
    );
    run(&mut worker, "two", &sub("notes"));
    worker.on_capability_revoked("two", None);
    assert!(collect(&mut worker).is_empty());
}

struct Capture(Sender<kehto_runtime::ServiceRuntimeContext>);
impl ServiceHandler for Capture {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }
    fn on_registered(&mut self, context: kehto_runtime::ServiceRuntimeContext) {
        self.0.send(context).unwrap();
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
}

#[test]
fn live_grants_and_original_registrations_are_both_required_for_relay_output() {
    let (capture, context) = mpsc::channel();
    let mut runtime = kehto_runtime::Runtime::default();
    let mut service = worker(Relay::default(), 0.0);
    runtime.register_service("relay", Capture(capture));
    let entry =
        kehto_runtime::SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["relay"]);
    let id = kehto_runtime::Identity::new("chat", "a".repeat(64));
    runtime.register_session(entry.clone());
    service.on_registered(context.recv_timeout(Duration::from_secs(2)).unwrap());
    run(&mut service, "w", &sub("notes"));
    service.flush().unwrap();
    assert!(runtime.revoke(&id, "relay:write"));
    service.on_capability_revoked("w", Some("relay:write"));
    assert_eq!(collect(&mut service).len(), 2);

    run(&mut service, "w", &sub("denied"));
    service.flush().unwrap();
    assert!(runtime.revoke(&id, "relay:read"));
    assert!(collect(&mut service).is_empty());
    service.on_capability_revoked("w", Some("relay:read"));
    assert!(runtime.grant(&id, "relay:read"));
    assert!(collect(&mut service).is_empty());

    run(&mut service, "w", &sub("old-session"));
    service.flush().unwrap();
    runtime.register_session(entry);
    assert!(collect(&mut service).is_empty());
    run(&mut service, "w", &sub("old-service"));
    service.flush().unwrap();
    runtime.register_service("relay", Relay::default());
    assert!(collect(&mut service).is_empty());
    service.fail();
    service.drain_messages(&mut |_, _| panic!("cannot report failures to a replacement"));
}

#[test]
fn a_regrant_cannot_resurrect_a_queued_execution() {
    let (mut service, seen, release) = paused(0.0);
    let mut selection = service
        .plan_relay_operation_async("w", &sub("first"))
        .unwrap();
    seen.recv_timeout(Duration::from_secs(2)).unwrap();
    run(&mut service, "w", &sub("cancelled"));
    service.on_capability_revoked("w", Some("relay:read"));
    run(&mut service, "w", &sub("cancelled"));
    release.send(()).unwrap();
    assert_eq!(collect(&mut service).len(), 2);
    assert_eq!(selection(), Some(Ok(plan())));
}

#[test]
fn malformed_planned_operations_cannot_reach_the_backend() {
    let mut service = worker(Relay::default(), 0.0);
    for invalid in [
        json!({"type":42}),
        json!({"type":"relay.query","id":"q"}),
        json!({"type":"relay.close","subId":"s"}),
        json!({"type":"relay.subscribe"}),
        json!({"type":"relay.publish","id":null}),
        json!({"type":"relay.publishEncrypted"}),
    ] {
        run(&mut service, "w", &invalid);
    }
    assert!(collect(&mut service).is_empty());
    assert_eq!(service.route_counts(), (0, 0));
    assert!(service.is_available());
}

#[test]
fn cancelling_a_running_selection_suppresses_its_late_wake() {
    let (release, pause) = mpsc::channel();
    let (started, seen) = mpsc::channel();
    let (wake, hints) = mpsc::channel();
    let mut options = ServiceWorkerOptions::new(Relay {
        started: Some(started),
        pause: Some(pause),
        ..Default::default()
    });
    options.on_deliveries_pending = Some(std::sync::Arc::new(move || wake.send(()).unwrap()));
    let mut service = start_service_worker("relay", options, Default::default()).unwrap();
    let plan = service
        .plan_relay_operation_async("w", &sub("in-progress"))
        .unwrap();
    seen.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(plan);
    release.send(()).unwrap();
    service.flush().unwrap();
    assert!(hints.try_recv().is_err());
}

#[test]
fn the_original_relay_signal_controls_queued_execution_and_late_results() {
    let (release, pause) = mpsc::channel();
    let (started, seen) = mpsc::channel();
    let (executed, calls) = mpsc::channel();
    let mut service = worker(
        Relay {
            started: Some(started),
            pause: Some(pause),
            executed: Some(executed),
            ..Default::default()
        },
        0.0,
    );
    let mut selection = service
        .plan_relay_operation_async("w", &sub("first"))
        .unwrap();
    seen.recv_timeout(Duration::from_secs(2)).unwrap();

    let expired = ApprovalSignal::default();
    expired.cancel();
    service.execute_relay_operation("w", &sub("expired"), &plan(), &expired, &mut |_| panic!());
    assert_eq!(service.route_counts(), (0, 0));

    let queued = ApprovalSignal::default();
    service.execute_relay_operation("w", &sub("queued"), &plan(), &queued, &mut |_| panic!());
    queued.cancel();
    let live = ApprovalSignal::default();
    service.execute_relay_operation("w", &sub("live"), &plan(), &live, &mut |_| panic!());
    release.send(()).unwrap();
    service.flush().unwrap();
    assert_eq!(selection(), Some(Ok(plan())));
    let backend = calls.try_recv().unwrap();
    assert!(calls.try_recv().is_err());
    assert!(!backend.aborted());
    live.cancel();
    assert!(backend.aborted());
    assert!(collect(&mut service).is_empty());
    assert_eq!(service.route_counts(), (0, 0));
}

#[test]
fn an_aborted_backend_reply_cannot_reenter_the_worker_queue() {
    let (wake, hints) = mpsc::channel();
    let mut options = ServiceWorkerOptions::new(Relay {
        cancel_before_reply: true,
        ..Default::default()
    });
    options.on_deliveries_pending = Some(std::sync::Arc::new(move || wake.send(()).unwrap()));
    let mut service = start_service_worker("relay", options, Default::default()).unwrap();
    let signal = ApprovalSignal::default();
    let publish = json!({"type":"relay.publish","id":"p"});
    service.execute_relay_operation("w", &publish, &plan(), &signal, &mut |_| panic!());
    assert!(collect(&mut service).is_empty());
    assert!(signal.aborted());
    assert!(hints.try_recv().is_err());
    assert_eq!(service.route_counts(), (0, 0));
}

// NAP-RELAY PR 2 at 9f30b35. The host's planner/executor contract is local.
// A missing executor must fail the publish without obtaining a signature.
struct Signer(Arc<AtomicBool>);

impl kehto_runtime::RelaySigner for Signer {
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        self.0.store(true, Ordering::Release);
        Err("must never be called".into())
    }
}

#[test]
fn absent_worker_planner_rejects_publication_before_signing() {
    use kehto_runtime::{RelayHandler, RelayOptions, Runtime, RuntimeAdapter, SessionEntry};
    use kehto_shell::{RuntimeWorkerOptions, ShellRuntime, start_runtime_worker};
    let signed = Arc::new(AtomicBool::new(false));
    let runtime = Runtime::new(RuntimeAdapter {
        relay: RelayHandler::new(RelayOptions {
            signer: Some(Box::new(Signer(signed.clone()))),
            ..Default::default()
        }),
        ..Default::default()
    });
    let (attached, registered) = mpsc::channel();
    let options = RuntimeWorkerOptions::default()
        .with_service("relay", ServiceWorkerOptions::new(Capture(attached)));
    let mut host = start_runtime_worker(runtime, options).unwrap();
    registered.recv_timeout(Duration::from_secs(2)).unwrap();
    let token = host
        .register_session(SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["relay"]))
        .unwrap();
    let message = json!({"type":"relay.publish","id":"b2",
        "event":{"kind":1,"content":"hello world","tags":[],"created_at":1234567890}});
    let output = host.handle_bound_message(&token, &message);
    assert_eq!(output.len(), 1);
    assert_eq!(
        output[0].message,
        json!({"type":"relay.publish.result","id":"b2","ok":false,
        "error":"relay operation requires explicit planned execution"})
    );
    assert!(!signed.load(Ordering::Acquire));
    assert!(host.is_current(&token));
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn a_withdrawn_executor_cannot_return_a_plan_or_fall_back_to_generic_dispatch() {
    let withdrawn = Arc::new(AtomicBool::new(false));
    let mut service = worker(
        Relay {
            withdraw: Some(withdrawn.clone()),
            withdraw_during_plan: true,
            ..Default::default()
        },
        0.0,
    );
    assert!(is_relay_planning_service_handler(&mut service));
    let planner = service.relay_planner().unwrap();
    let mut pending = planner
        .plan_relay_operation_async("w", &sub("late"))
        .unwrap();
    service.flush().unwrap();
    assert_eq!(pending(), Some(Err("relay service unavailable".into())));
    assert!(withdrawn.load(Ordering::Acquire));
    assert_eq!(
        service.plan_relay_operation("w", &sub("gone")),
        Err("relay service unavailable".into())
    );

    withdrawn.store(false, Ordering::Release);
    let mut service = worker(
        Relay {
            withdraw: Some(withdrawn.clone()),
            ..Default::default()
        },
        0.0,
    );
    let request = sub("lost");
    assert_eq!(service.plan_relay_operation("w", &request), Ok(plan()));
    withdrawn.store(true, Ordering::Release);
    run(&mut service, "w", &request);
    assert_eq!(
        collect(&mut service),
        [(
            "w".into(),
            json!({"type":"relay.closed","subId":"lost","reason":"relay service unavailable"})
        )]
    );
    assert_eq!(service.route_counts(), (0, 0));
    assert!(collect(&mut service).is_empty());
    assert!(service.is_available());
}
