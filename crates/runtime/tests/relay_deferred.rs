//! Nonblocking planning and stale reply tests, based on relay-async-plan.test.ts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionLifetime, PermissionPrincipal, RelayHandler,
    RelayOperationPlan, RelayOptions, RelayPlanPoller, RuntimePermissions, ServiceDescriptor,
    ServiceHandler,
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

    fn plan_relay_operation(
        &mut self,
        _: &str,
        _: &Value,
    ) -> Option<Result<RelayOperationPlan, String>> {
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
        send: &mut dyn FnMut(Value),
    ) {
        self.executed.push((message.clone(), plan.clone()));
        send(json!({"type":"relay.eose","subId":message["subId"]}));
    }

    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        assert_eq!(message["type"], "relay.close");
        self.closed.push(message["subId"].as_str().unwrap().into());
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

#[test]
fn operation_authority_is_required_when_the_deferred_plan_resolves() {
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
    let permissions = Mutex::new(permissions);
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
