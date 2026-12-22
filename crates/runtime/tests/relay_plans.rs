//! Runtime approval and worker-planning cases from the web runtime at cce65053.
//! Sources: relay-hint-authority, relay-query-approvals, relay-failure-reasons,
//! relay-async-plan and relay-network-compatibility.

use std::sync::{Arc, Mutex};

use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionLifetime, PermissionPrincipal,
    PermissionRequirement, RelayHandler, RelayOperationPlan, RelayOptions, RuntimePermissions,
    ServiceDescriptor, ServiceHandler, relay_requirements,
};
use serde_json::{Value, json};

const HINT: &str = "wss://hint.example/group";
const WINDOW: &str = "window";
type Authority = Mutex<RuntimePermissions>;

fn authority(adapter: PermissionAdapter) -> Authority {
    let mut permissions = RuntimePermissions::new(adapter).unwrap();
    let hash = "a".repeat(64);
    let principal = PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: hash.clone(),
    };
    permissions.register(WINDOW, principal, &hash).unwrap();
    Mutex::new(permissions)
}

fn allow() -> PermissionAdapter {
    PermissionAdapter {
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    }
}

fn subscription() -> Value {
    json!({"type":"relay.subscribe","id":"request","subId":"subscription","filters":[{"kinds":[1]}]})
}

fn plan(relays: &[&str]) -> RelayOperationPlan {
    RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: relays.iter().map(|s| s.to_string()).collect(),
        local_only: relays.is_empty(),
    }
}

#[derive(Default)]
struct Planned {
    response: Option<Result<RelayOperationPlan, String>>,
    executions: Vec<(Value, RelayOperationPlan)>,
    closes: Vec<String>,
}

impl Planned {
    fn new(relays: &[&str]) -> Self {
        Self {
            response: Some(Ok(plan(relays))),
            ..Default::default()
        }
    }
}

impl ServiceHandler for Planned {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn plan_relay_operation(
        &mut self,
        _: &str,
        _: &Value,
    ) -> Option<Result<RelayOperationPlan, String>> {
        self.response.clone()
    }

    fn execute_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        send: &mut dyn FnMut(Value),
    ) {
        self.executions.push((message.clone(), plan.clone()));
        send(json!({"type":"relay.eose","subId":message["subId"]}));
    }

    fn handle_message(&mut self, _: &str, message: &Value, _: &mut dyn FnMut(Value)) {
        assert_eq!(message["type"], "relay.close");
        self.closes.push(message["subId"].as_str().unwrap().into());
    }
}

fn dispatch(
    handler: &mut RelayHandler,
    service: &mut Planned,
    message: &Value,
    authority: Option<&Authority>,
) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.handle_message_with_permissions(WINDOW, message, Some(service), authority, &mut |m| {
        replies.push(m)
    });
    replies
}

#[test]
fn one_requirement_per_valid_websocket_origin_in_insertion_order() {
    let chosen = plan(&[
        "wss://hint.example:443/a",
        HINT,
        "ws://second.example:8080/b",
        "wss://HINT.example/other",
    ]);
    let requirements = relay_requirements(&chosen).unwrap();
    assert_eq!(requirements[0], PermissionRequirement::interface("relay"));
    assert_eq!(requirements.len(), 3);
    for (scope, value) in requirements[1..]
        .iter()
        .zip(["wss://hint.example", "ws://second.example:8080"])
    {
        assert_eq!(
            serde_json::to_value(scope).unwrap(),
            json!({
                "category":"network", "domain":"relay", "operation":"relay.network",
                "scope":{"kind":"origin","value":value}
            })
        );
    }
    for value in [
        "wss://user:secret@relay.example",
        "wss://relay.example:invalid",
        "wss://relay.example/#fragment",
        "wss://relay.example/#",
        "https://relay.example",
        "invalid",
        "wss://relay.example/a b",
        "wss://relay.example\\example.org",
    ] {
        assert_eq!(
            relay_requirements(&plan(&[value])),
            Err("invalid relay destination"),
            "{value}"
        );
    }
}

#[test]
fn approvals_see_the_exact_origin_and_services_execute_only_immutable_destinations() {
    let requested = Arc::new(Mutex::new(Vec::new()));
    let record = requested.clone();
    let authority = authority(PermissionAdapter {
        prompt: Some(Box::new(move |prompt| {
            record.lock().unwrap().push(prompt.missing.clone());
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    });
    let mut service = Planned::new(&[HINT, HINT]);
    let mut handler = RelayHandler::default();
    let mut request = subscription();
    request["relay"] = json!(HINT);
    let replies = dispatch(&mut handler, &mut service, &request, Some(&authority));
    assert_eq!(
        replies,
        vec![json!({"type":"relay.eose","subId":"subscription"})]
    );
    assert_eq!(service.executions.len(), 1);
    assert_eq!(service.executions[0], (request.clone(), plan(&[HINT])));
    assert_eq!(
        requested.lock().unwrap()[0],
        relay_requirements(&plan(&[HINT])).unwrap()
    );

    request["relay"] = json!("wss://different.example");
    let reply = dispatch(&mut handler, &mut service, &request, Some(&authority));
    assert_eq!(reply[0]["reason"], "invalid relay destination");
    assert_eq!(service.executions.len(), 1);
    let network = authority
        .lock()
        .unwrap()
        .grants()
        .iter()
        .find(|g| g.permission.operation == "relay.network")
        .unwrap()
        .id
        .clone();
    authority.lock().unwrap().revoke(&network);
    assert!(handler.poll(Some(&mut service)).is_empty());
    assert_eq!(service.closes, ["subscription"]);
    assert!(handler.get_subscriptions().is_empty());
}

#[test]
fn authorization_refusal_busy_capacity_and_validation_keep_their_reasons() {
    let mut handler = RelayHandler::default();
    let mut service = Planned::new(&[HINT]);
    let request = subscription();
    let denied = PermissionAdapter {
        prompt: Some(Box::new(|_| ApprovalAnswer::Deny(PermissionLifetime::Once))),
        ..Default::default()
    };
    let mut busy = allow();
    busy.max_pending = 1;
    let busy = authority(busy);
    let _ticket = busy
        .lock()
        .unwrap()
        .begin_approval(
            WINDOW,
            "relay.subscribe",
            &relay_requirements(&plan(&[HINT])).unwrap(),
        )
        .unwrap();
    let mut capacity = allow();
    capacity.policy.max_grants = Some(1);
    let mut small = allow();
    small.policy.max_requirements = Some(1);
    for (manager, reason) in [
        (
            authority(denied),
            "relay authorization unavailable or denied",
        ),
        (authority(Default::default()), "approval unavailable"),
        (busy, "approval busy"),
        (authority(capacity), "approval capacity reached"),
        (authority(small), "too many relays"),
    ] {
        let reply = dispatch(&mut handler, &mut service, &request, Some(&manager));
        assert_eq!(
            reply,
            vec![json!({"type":"relay.closed","subId":"subscription","reason":reason})]
        );
    }
    assert!(service.executions.is_empty());
}

#[test]
fn quiet_authorized_operations_and_rate_limited_migration_warnings() {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let sink = warnings.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        warn: Box::new(move |m| sink.lock().unwrap().push(m)),
        ..Default::default()
    });
    let approved = authority(allow());
    let mut scoped = subscription();
    scoped["relay"] = json!(HINT);
    let mut service = Planned::new(&[HINT]);
    assert_eq!(
        dispatch(&mut handler, &mut service, &scoped, None)[0]["reason"],
        "relay authorization unavailable or denied"
    );
    assert!(service.executions.is_empty());
    dispatch(&mut handler, &mut service, &scoped, Some(&approved));
    dispatch(&mut handler, &mut Planned::new(&[]), &subscription(), None);
    let query = json!({"type":"relay.query","filters":[],"id":"query","relay":HINT});
    let mut legacy = Planned::default();
    assert_eq!(
        dispatch(&mut handler, &mut service, &query, None)[0]["error"],
        "relay authorization unavailable or denied"
    );
    assert!(warnings.lock().unwrap().is_empty());
    for _ in 0..2 {
        assert_eq!(
            dispatch(&mut handler, &mut service, &query, Some(&approved))[0]["events"],
            json!([])
        );
        dispatch(&mut handler, &mut service, &subscription(), None);
        assert_eq!(
            dispatch(&mut handler, &mut legacy, &query, None)[0]["error"],
            "relay service requires explicit planned execution"
        );
        let publish = json!({"type":"relay.publish","event":{},"id":"p"});
        assert_eq!(
            dispatch(&mut handler, &mut legacy, &publish, None)[0]["error"],
            "relay operation requires explicit planned execution"
        );
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 3);
    for (warning, (id, replacement)) in warnings.iter().zip([
        ("KEHTO_COMPAT_RELAY_QUERY_HINT", "relay.subscribe"),
        ("FW-RELAY-NETWORK-LEGACY-001", "RuntimeAdapter.permissions"),
        ("FW-RELAY-SERVICE-LEGACY-001", "plan_relay_operation"),
    ]) {
        assert!(
            warning.contains(id)
                && warning.contains(replacement)
                && warning.contains("once per relay handler")
        );
        assert!(!warning.contains("hint.example"));
    }
    assert!(legacy.executions.is_empty());
}

#[test]
fn late_plans_cannot_reopen_replaced_or_closed_subscriptions() {
    let mut handler = RelayHandler::default();
    let mut service = Planned::new(&[]);
    let mut message = subscription();
    let mut replies = Vec::new();
    let mut send = |m| replies.push(m);
    let old = handler
        .begin_relay_plan(WINDOW, &message, &mut send)
        .unwrap();
    message["filters"] = json!([{"kinds":[7]}]);
    let new = handler
        .begin_relay_plan(WINDOW, &message, &mut send)
        .unwrap();
    assert_eq!(old.window_id(), WINDOW);
    assert_eq!(old.message()["filters"], json!([{"kinds":[1]}]));
    handler.complete_relay_plan(new, Ok(plan(&[])), Some(&mut service), None, &mut send);
    handler.complete_relay_plan(old, Ok(plan(&[])), Some(&mut service), None, &mut send);
    assert_eq!(service.executions.len(), 1);
    assert_eq!(service.executions[0].0["filters"], json!([{"kinds":[7]}]));
    let pending = handler
        .begin_relay_plan(WINDOW, &message, &mut send)
        .unwrap();
    handler.handle_message(
        WINDOW,
        &json!({"type":"relay.close","id":"close","subId":"subscription"}),
        Some(&mut service),
        &mut send,
    );
    handler.complete_relay_plan(pending, Ok(plan(&[])), Some(&mut service), None, &mut send);
    let orphan = handler
        .begin_relay_plan(WINDOW, &message, &mut send)
        .unwrap();
    handler.destroy_window(WINDOW);
    handler.complete_relay_plan(
        orphan,
        Err("link closed".into()),
        Some(&mut service),
        None,
        &mut send,
    );
    assert_eq!(service.executions.len(), 1);
    assert_eq!(
        replies,
        vec![
            json!({"type":"relay.eose","subId":"subscription"}),
            json!({"type":"relay.closed","subId":"subscription","message":""})
        ]
    );
}

#[test]
fn planner_rejection_never_leaks_internal_errors_or_masquerades_as_a_denial() {
    let mut handler = RelayHandler::default();
    let mut service = Planned::new(&[]);
    let mut messages = Vec::new();
    let mut send = |m| messages.push(m);
    for request in [
        subscription(),
        json!({"type":"relay.publish","id":"p","event":{}}),
        json!({"type":"relay.query","id":"q","filters":[]}),
    ] {
        let pending = handler
            .begin_relay_plan(WINDOW, &request, &mut send)
            .unwrap();
        handler.complete_relay_plan(
            pending,
            Err("provider connection lost".into()),
            Some(&mut service),
            None,
            &mut send,
        );
    }
    assert_eq!(
        messages,
        vec![
            json!({"type":"relay.closed","subId":"subscription","reason":"relay service unavailable"}),
            json!({"type":"relay.publish.result","id":"p","ok":false,"error":"relay service unavailable"}),
            json!({"type":"relay.query.result","id":"q","error":"relay service unavailable"}),
        ]
    );
    for (reason, subscribe, query, publish) in [
        (
            "relay service unavailable",
            "relay service unavailable",
            "relay service unavailable",
            "relay service unavailable",
        ),
        (
            "invalid relay destination",
            "invalid relay destination",
            "invalid relay destination",
            "relay operation requires explicit planned execution",
        ),
    ] {
        service.response = Some(Err(reason.into()));
        assert_eq!(
            dispatch(&mut handler, &mut service, &subscription(), None)[0]["reason"],
            subscribe
        );
        assert_eq!(
            dispatch(
                &mut handler,
                &mut service,
                &json!({"type":"relay.query","id":"q","filters":[]}),
                None
            )[0]["error"],
            query
        );
        assert_eq!(
            dispatch(
                &mut handler,
                &mut service,
                &json!({"type":"relay.publish","id":"p","event":{}}),
                None
            )[0]["error"],
            publish
        );
    }
    assert!(service.executions.is_empty());
}
