//! Nonblocking planning and stale reply tests, based on relay-async-plan.test.ts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionLifetime, PermissionPrincipal,
    PermissionRequirement, RelayHandler, RelayOperationPlan, RelayOptions, RelayPlanPoller,
    RelayPlanningServiceHandler, RuntimePermissions, ServiceDescriptor, ServiceHandler,
};
use serde_json::{Value, json};

#[derive(Default)]
struct Worker {
    pending: Vec<mpsc::Sender<Result<RelayOperationPlan, String>>>,
    executed: Vec<(Value, RelayOperationPlan)>,
    closed: Vec<String>,
}

impl ServiceHandler for Worker {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        assert_eq!(message["type"], "relay.close");
        self.closed.push(message["subId"].as_str().unwrap().into());
    }
}

impl RelayPlanningServiceHandler for Worker {
    fn plan_relay_operation(&mut self, _: &str, _: &Value) -> Result<RelayOperationPlan, String> {
        panic!("Synchronous selection cannot be mixed into an active async plan")
    }

    fn plan_relay_operation_async(&mut self, _: &str, _: &Value) -> Option<RelayPlanPoller> {
        let (sender, receiver) = mpsc::channel();
        self.pending.push(sender);
        Some(Box::new(move || receiver.try_recv().ok()))
    }

    fn execute_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &kehto_runtime::ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        assert!(!signal.aborted());
        self.executed.push((message.clone(), plan.clone()));
        send(json!({"type":"relay.eose","subId":message["subId"]}));
    }
}

fn local() -> RelayOperationPlan {
    RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: vec![],
        local_only: true,
    }
}

fn subscribe() -> Value {
    json!({"type":"relay.subscribe","id":"a1","subId":"s1","filters":[{"kinds":[1]}]})
}

fn submit(handler: &mut RelayHandler, service: &mut Worker, request: &Value) {
    handler.handle_message("w1", request, Some(service), &mut |m| {
        panic!("planned prematurely {m}")
    });
}

#[test]
fn latest_request_wins_and_dropping_the_poller_cancels_the_worker() {
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let mut message = subscribe();
    submit(&mut handler, &mut worker, &message);
    assert!(handler.poll(Some(&mut worker)).is_empty());
    assert!(worker.executed.is_empty());
    message["filters"] = json!([{"kinds":[7]}]);
    submit(&mut handler, &mut worker, &message);
    assert!(worker.pending[0].send(Ok(local())).is_err());
    worker.pending[1].send(Ok(local())).unwrap();
    message["filters"] = json!([{"kinds":[3]}]);
    assert_eq!(
        handler.poll(Some(&mut worker)),
        vec![("w1".into(), json!({"type":"relay.eose","subId":"s1"}))]
    );
    assert_eq!(worker.executed[0].0["filters"], json!([{"kinds":[7]}]));
    assert!(handler.poll(Some(&mut worker)).is_empty());
    handler.reset_service();
    assert!(handler.get_subscriptions().is_empty());

    submit(&mut handler, &mut worker, &message);
    handler.handle_message(
        "w1",
        &json!({"type":"relay.close","id":"end","subId":"s1"}),
        Some(&mut worker),
        &mut |m| assert_eq!(m["type"], "relay.closed"),
    );
    assert!(worker.pending[2].send(Ok(local())).is_err());
    submit(&mut handler, &mut worker, &message);
    handler.destroy_window("w1");
    assert!(worker.pending[3].send(Ok(local())).is_err());
    submit(&mut handler, &mut worker, &message);
    handler.reset_service();
    assert!(worker.pending[4].send(Ok(local())).is_err());
    assert_eq!(worker.executed.len(), 1);
}

#[test]
fn unreachable_service_timeout_and_async_rejection_preserve_wire_correlation() {
    let clock = Arc::new(AtomicU64::new(100));
    let now = clock.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(move || now.load(Ordering::Acquire)),
        ..Default::default()
    });
    let mut worker = Worker::default();
    let query = json!({"type":"relay.query","filters":[],"id":"q"});
    submit(&mut handler, &mut worker, &query);
    worker.pending[0]
        .send(Err("invalid relay destination".into()))
        .unwrap();
    assert_eq!(
        handler.poll(Some(&mut worker))[0].1,
        json!({"type":"relay.query.result","id":"q","error":"invalid relay destination"})
    );
    submit(&mut handler, &mut worker, &query);
    clock.store(115, Ordering::Release);
    assert_eq!(
        handler.poll(Some(&mut worker))[0].1["error"],
        "relay service unavailable"
    );
    submit(&mut handler, &mut worker, &subscribe());
    assert_eq!(
        handler.poll(None)[0].1["reason"],
        "relay service unavailable"
    );
    assert!(worker.executed.is_empty());
}

fn registered_policy() -> Mutex<RuntimePermissions> {
    let mut permissions = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    let hash = "a".repeat(64);
    permissions
        .register(
            "w1",
            PermissionPrincipal::Development {
                target: "http://localhost:5173".into(),
                artifact_hash: hash.clone(),
            },
            &hash,
        )
        .unwrap();
    Mutex::new(permissions)
}

#[test]
fn operation_authority_is_required_when_the_deferred_plan_resolves() {
    let permissions = registered_policy();
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let mut query = json!({"type":"relay.query","id":"q","filters":[{"kinds":[1]}]});
    for _ in 0..2 {
        handler.handle_message_with_permissions(
            "w1",
            &query,
            Some(&mut worker),
            Some(&permissions),
            &mut |_| panic!("early reply"),
        );
        worker
            .pending
            .last()
            .unwrap()
            .send(Ok(RelayOperationPlan {
                operation: "query".into(),
                relay_urls: vec!["wss://approved.example".into()],
                local_only: false,
            }))
            .unwrap();
        if worker.pending.len() == 1 {
            assert_eq!(
                handler.poll(Some(&mut worker))[0].1["error"],
                "relay authorization unavailable or denied"
            );
        }
    }
    let deliveries = handler.poll_with_permissions(Some(&mut worker), Some(&permissions));
    assert_eq!(
        deliveries,
        vec![(
            "w1".into(),
            json!({"type":"relay.query.result","id":"q","events":[]})
        )]
    );
    assert_eq!(worker.executed.len(), 1);
    assert_eq!(worker.executed[0].0["type"], "relay.subscribe");
    assert_eq!(worker.executed[0].1.operation, "query");
    assert_eq!(worker.closed[0], worker.executed[0].0["subId"]);
    query["filters"] = json!([{"kinds":[29000]}]);
    let mut replies = Vec::new();
    handler.handle_message("w1", &query, Some(&mut worker), &mut |m| replies.push(m));
    assert_eq!(replies[0]["events"], json!([]));
    assert_eq!(worker.pending.len(), 2);
}

fn submit_scoped(
    handler: &mut RelayHandler,
    worker: &mut Worker,
    permissions: &Mutex<RuntimePermissions>,
) {
    handler.handle_message_with_permissions(
        "w1",
        &subscribe(),
        Some(worker),
        Some(permissions),
        &mut |_| panic!("early reply"),
    );
}

#[test]
fn an_unregistered_window_cannot_start_a_destination_worker() {
    let permissions = registered_policy();
    permissions.lock().unwrap().retire("w1");
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let mut replies = Vec::new();
    handler.handle_message_with_permissions(
        "w1",
        &subscribe(),
        Some(&mut worker),
        Some(&permissions),
        &mut |reply| replies.push(reply),
    );
    assert_eq!(
        replies,
        [json!({"type":"relay.closed","subId":"s1","reason":"approval unavailable"})]
    );
    assert!(worker.pending.is_empty());
}

#[test]
fn permission_contention_keeps_the_worker_and_its_original_deadline() {
    let clock = Arc::new(AtomicU64::new(100));
    let now = clock.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(move || now.load(Ordering::Acquire)),
        ..Default::default()
    });
    let permissions = registered_policy();
    let mut worker = Worker::default();
    submit_scoped(&mut handler, &mut worker, &permissions);
    worker.pending[0].send(Ok(local())).unwrap();
    let held = permissions.lock().unwrap();
    assert!(
        handler
            .poll_with_permissions(Some(&mut worker), Some(&permissions))
            .is_empty()
    );
    assert!(worker.executed.is_empty());
    drop(held);
    assert_eq!(
        handler.poll_with_permissions(Some(&mut worker), Some(&permissions)),
        [("w1".into(), json!({"type":"relay.eose","subId":"s1"}))]
    );

    submit_scoped(&mut handler, &mut worker, &permissions);
    let _held = permissions.lock().unwrap();
    clock.store(114, Ordering::Release);
    assert!(
        handler
            .poll_with_permissions(Some(&mut worker), Some(&permissions))
            .is_empty()
    );
    clock.store(115, Ordering::Release);
    assert_eq!(
        handler.poll_with_permissions(Some(&mut worker), Some(&permissions)),
        [(
            "w1".into(),
            json!({"type":"relay.closed","subId":"s1","reason":"approval busy"})
        )]
    );
    assert!(worker.pending[1].send(Ok(local())).is_err());
    assert_eq!(worker.executed.len(), 1);
}

#[test]
fn foreign_authority_or_window_reuse_cannot_claim_a_scoped_worker() {
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let original = registered_policy();
    let foreign = registered_policy();
    for (index, completion) in [&foreign, &original].into_iter().enumerate() {
        submit_scoped(&mut handler, &mut worker, &original);
        if index == 1 {
            let mut policy = original.lock().unwrap();
            let principal = policy.principals()[0].clone();
            policy.register("w1", principal, &"a".repeat(64)).unwrap();
        }
        assert!(
            handler
                .poll_with_permissions(Some(&mut worker), Some(completion))
                .is_empty()
        );
        assert!(worker.pending[index].send(Ok(local())).is_err());
        assert!(completion.lock().unwrap().grants().is_empty());
    }
    assert!(worker.executed.is_empty());
}

#[test]
fn restoring_a_revoked_grant_does_not_restart_the_old_worker() {
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let permissions = registered_policy();
    let grant = |policy: &mut RuntimePermissions| {
        policy
            .authorize(
                "w1",
                "relay.subscribe",
                &[PermissionRequirement::interface("relay")],
            )
            .unwrap();
        policy.grants()[0].id.clone()
    };
    let old = grant(&mut permissions.lock().unwrap());
    submit_scoped(&mut handler, &mut worker, &permissions);
    assert!(permissions.lock().unwrap().revoke(&old));
    assert_ne!(grant(&mut permissions.lock().unwrap()), old);
    assert_eq!(
        handler.poll_with_permissions(Some(&mut worker), Some(&permissions)),
        [(
            "w1".into(),
            json!({"type":"relay.closed","subId":"s1","reason":"relay authorization cancelled"})
        )]
    );
    assert!(
        handler
            .poll_with_permissions(Some(&mut worker), Some(&permissions))
            .is_empty()
    );
    assert!(worker.pending[0].send(Ok(local())).is_err());
    assert!(worker.executed.is_empty());
    submit_scoped(&mut handler, &mut worker, &permissions);
    worker.pending[1].send(Ok(local())).unwrap();
    assert_eq!(
        handler.poll_with_permissions(Some(&mut worker), Some(&permissions))[0].1["type"],
        "relay.eose"
    );
    assert_eq!(worker.executed.len(), 1);
}

#[test]
fn read_and_write_revocation_cancel_only_their_own_worker_plans() {
    let mut handler = RelayHandler::default();
    let mut worker = Worker::default();
    let publish = json!({"type":"relay.publish","id":"p","event":{}});
    let query = json!({"type":"relay.query","filters":[],"id":"q"});
    for message in [&publish, &query, &subscribe()] {
        submit(&mut handler, &mut worker, message);
    }
    assert!(handler.revoke_relay_publishes("other").is_empty());
    assert_eq!(
        handler.revoke_relay_publishes("w1"),
        [json!({"type":"relay.publish.result","id":"p","ok":false,"error":"denied: relay:write"})]
    );
    assert!(worker.pending[0].send(Ok(local())).is_err());
    worker.pending[2].send(Ok(local())).unwrap();
    assert_eq!(
        handler.poll(Some(&mut worker))[0].1,
        json!({"type":"relay.eose","subId":"s1"})
    );

    // The superseding plan and current stream share one terminal message.
    submit(&mut handler, &mut worker, &subscribe());
    let mut another = subscribe();
    another["subId"] = json!("s2");
    submit(&mut handler, &mut worker, &another);
    submit(&mut handler, &mut worker, &publish);
    let replies = handler.revoke_relay_subscriptions("w1", Some(&mut worker));
    assert_eq!(replies.len(), 3);
    for id in ["s1", "s2"] {
        assert!(
            replies
                .contains(&json!({"type":"relay.closed","subId":id,"reason":"denied: relay:read"}))
        );
    }
    assert!(replies.contains(
        &json!({"type":"relay.query.result","id":"q","error":"relay authorization cancelled"})
    ));
    for index in [1, 3, 4] {
        assert!(worker.pending[index].send(Ok(local())).is_err());
    }
    assert_eq!(worker.closed, ["s1"]);
    assert!(
        handler
            .revoke_relay_subscriptions("w1", Some(&mut worker))
            .is_empty()
    );
    worker.pending[5].send(Ok(local())).unwrap();
    assert_eq!(
        handler.poll(Some(&mut worker))[0].1["error"],
        "no signer configured"
    );
}

#[test]
fn abandoned_external_plans_are_not_reported_as_live_when_revoked() {
    let mut handler = RelayHandler::default();
    let request = json!({"type":"relay.publish","id":"p","event":{}});
    let abandoned = handler
        .begin_relay_plan("w1", &request, &mut |_| unreachable!())
        .unwrap();
    drop(abandoned);
    assert!(handler.revoke_relay_publishes("w1").is_empty());
    let active = handler
        .begin_relay_plan("w1", &request, &mut |_| unreachable!())
        .unwrap();
    handler.destroy_window("w1");
    handler.complete_relay_plan(active, Ok(local()), None, None, &mut |_| unreachable!());
}

enum FailingService {
    Plan,
    Start,
    Poll,
    Execute,
    Close(usize),
}

impl ServiceHandler for FailingService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] == "relay.close" {
            if let Self::Close(n) = self {
                *n += 1;
                panic!("unsubscribe failed")
            }
        } else if matches!(self, Self::Execute) {
            panic!("private execution details")
        } else {
            send(json!({"type":"relay.eose","subId":message["subId"]}));
        }
    }
}

impl RelayPlanningServiceHandler for FailingService {
    fn plan_relay_operation(&mut self, _: &str, _: &Value) -> Result<RelayOperationPlan, String> {
        if matches!(self, Self::Plan) {
            panic!("private planning details")
        }
        Ok(local())
    }

    fn plan_relay_operation_async(&mut self, _: &str, _: &Value) -> Option<RelayPlanPoller> {
        match self {
            Self::Start => panic!("worker initialization failed"),
            Self::Poll => Some(Box::new(|| panic!("worker failed"))),
            _ => None,
        }
    }

    fn execute_relay_operation(
        &mut self,
        window: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &kehto_runtime::ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        kehto_runtime::execute_local_relay_operation(self, window, message, plan, signal, send);
    }
}

#[test]
fn unwinding_services_do_not_leak_host_errors_or_leave_live_readers() {
    let mut handler = RelayHandler::default();
    for mut service in [
        FailingService::Plan,
        FailingService::Start,
        FailingService::Poll,
        FailingService::Execute,
    ] {
        let mut responses = Vec::new();
        handler.handle_message("w1", &subscribe(), Some(&mut service), &mut |response| {
            responses.push(response)
        });
        responses.extend(handler.poll(Some(&mut service)).into_iter().map(|(_, m)| m));
        assert_eq!(
            responses,
            [json!({"type":"relay.closed","subId":"s1","reason":"relay service unavailable"})]
        );
        assert!(handler.get_subscriptions().is_empty());
    }
}

#[test]
fn a_panicking_unsubscribe_cannot_block_sibling_cleanup() {
    let mut handler = RelayHandler::default();
    let mut service = FailingService::Close(0);
    for id in ["s1", "s2"] {
        let mut request = subscribe();
        request["subId"] = json!(id);
        handler.handle_message("w1", &request, Some(&mut service), &mut |m| {
            assert_eq!(m["type"], "relay.eose")
        });
    }
    assert_eq!(
        handler
            .revoke_relay_subscriptions("w1", Some(&mut service))
            .len(),
        2
    );
    assert!(matches!(service, FailingService::Close(2)));
    assert!(handler.get_subscriptions().is_empty());
}
