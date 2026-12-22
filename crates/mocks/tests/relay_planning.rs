//! NAP-RELAY PR 2 (9f30b35). The paired planner is a host contract.
//! The web mock plans four operations against its in-memory store.

use kehto_mocks::{
    MOCK_RELAY_URLS, MockOptions, MockService, create_mock_relay_service,
    create_mock_theme_service, mock_pubkey,
};
use kehto_runtime::{
    ApprovalSignal, RelayOperationPlan, RelayPlanningServiceHandler, Runtime, ServiceHandler,
    SessionEntry, is_relay_planning_service_handler,
};
use serde_json::{Value, json};

fn execute(
    service: &mut MockService,
    message: &Value,
    plan: &RelayOperationPlan,
    signal: &ApprovalSignal,
) -> Vec<Value> {
    let mut replies = vec![];
    service.execute_relay_operation("panel", message, plan, signal, &mut |reply| {
        replies.push(reply)
    });
    replies
}

#[test]
fn the_builtin_relay_matches_web_plans_and_approved_replies() {
    let web: Vec<Value> = serde_json::from_str(include_str!("web/relay_planning.json")).unwrap();
    let mut theme = create_mock_theme_service(MockOptions::default());
    assert!(!is_relay_planning_service_handler(&mut theme));
    assert_eq!(web.len(), 4);
    for case in web {
        let mut relay = create_mock_relay_service(MockOptions::default());
        assert!(is_relay_planning_service_handler(&mut relay));
        let request = &case["request"];
        let plan = relay
            .relay_planner()
            .unwrap()
            .plan_relay_operation("panel", request)
            .unwrap();
        assert_eq!(json!(plan), case["plan"]);
        assert!(theme.plan_relay_operation("panel", request).is_err());
        assert!(execute(&mut theme, request, &plan, &ApprovalSignal::default()).is_empty());
        let cancelled = ApprovalSignal::default();
        cancelled.cancel();
        assert_eq!(
            json!(execute(&mut relay, request, &plan, &cancelled)),
            case["cancelled"]
        );
        assert_eq!(relay.mock.calls(), 0);
        assert_eq!(
            json!(execute(
                &mut relay,
                request,
                &plan,
                &ApprovalSignal::default()
            )),
            case["approved"]
        );
        assert_eq!(relay.mock.calls(), 1);
    }
    assert_eq!(theme.mock.calls(), 0);
}

#[test]
fn cancelled_or_nonlocal_plans_never_reach_the_store() {
    let mut relay = create_mock_relay_service(MockOptions::default());
    let publish = json!({"type":"relay.publish","id":"pub","event":{"kind":42,"content":"local"}});
    let before = relay.mock.state();
    let plan = relay.plan_relay_operation("panel", &publish).unwrap();
    let cancelled = ApprovalSignal::default();
    cancelled.cancel();
    assert!(execute(&mut relay, &publish, &plan, &cancelled).is_empty());
    let signal = ApprovalSignal::default();
    let wrong = RelayOperationPlan {
        operation: "query".into(),
        ..plan.clone()
    };
    assert!(execute(&mut relay, &publish, &wrong, &signal).is_empty());
    for invalid in [
        RelayOperationPlan {
            local_only: false,
            ..plan.clone()
        },
        RelayOperationPlan {
            relay_urls: vec![MOCK_RELAY_URLS[0].into()],
            ..plan.clone()
        },
    ] {
        let errors = execute(&mut relay, &publish, &invalid, &signal);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["type"], "relay.publish.result");
        assert_eq!(errors[0]["id"], "pub");
        assert_eq!(errors[0]["ok"], false);
        assert!(errors[0]["error"].is_string());
    }
    assert_eq!(relay.mock.calls(), 0);
    assert_eq!(relay.mock.state(), before);
    assert!(relay.mock.sent().is_empty());
    let replies = execute(&mut relay, &publish, &plan, &signal);
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(relay.mock.calls(), 1);
    assert_eq!(
        relay.mock.state()["published"],
        json!([replies[0]["event"]])
    );
}

#[test]
fn cancelling_replay_stops_the_batch_and_the_live_listener() {
    let mut relay = create_mock_relay_service(MockOptions::default());
    let fixture = json!({"kind":42,"content":"fixture"});
    relay.inject(&fixture, "alice");
    let subscribe = json!({"type":"relay.subscribe","subId":"sub","filters":[{"kinds":[42]}]});
    let plan = relay.plan_relay_operation("panel", &subscribe).unwrap();
    let signal = ApprovalSignal::default();
    let mut received = vec![];
    relay.execute_relay_operation("panel", &subscribe, &plan, &signal, &mut |reply| {
        received.push(reply);
        signal.cancel();
    });
    assert_eq!(received.len(), 1);
    assert_eq!(received[0]["type"], "relay.event");
    let before = relay.mock.sent();
    relay.inject(&fixture, "bob");
    assert_eq!(relay.mock.sent(), before);
}

#[test]
fn cancellation_drops_only_the_affected_delayed_responses() {
    let mut relay = create_mock_relay_service(MockOptions {
        latency_ms: 5,
        ..Default::default()
    });
    let mut query = json!({"type":"relay.query","id":"first","filters":[{"kinds":[42]}]});
    let plan = relay.plan_relay_operation("panel", &query).unwrap();
    let first = ApprovalSignal::default();
    assert!(execute(&mut relay, &query, &plan, &first).is_empty());
    query["id"] = json!("second");
    assert!(execute(&mut relay, &query, &plan, &ApprovalSignal::default()).is_empty());
    first.cancel();
    let messages = relay.mock.advance_by(5);
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].message,
        json!({"type":"relay.query.result","id":"second","events":[]})
    );
    assert_eq!(relay.mock.calls(), 2);
}

#[test]
fn runtime_query_uses_a_temporary_subscription_and_retires_the_reader() {
    let relay = create_mock_relay_service(MockOptions::default());
    let event = relay.inject(&json!({"kind":42,"content":"read once"}), "alice");
    let mut runtime = Runtime::default();
    runtime.register_service("relay", relay.clone());
    let token = runtime.register_session(
        SessionEntry::new("panel", "notes", "a".repeat(64)).with_domains(["relay"]),
    );
    let query = json!({"type":"relay.query","id":"read","filters":[{"kinds":[42]}]});
    let result = runtime.handle_bound_message(&token, &query);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].message["type"], "relay.query.result");
    assert_eq!(result[0].message["id"], "read");
    assert_eq!(result[0].message["events"][0]["event"], event);
    assert_eq!(relay.mock.calls(), 2);
    relay.inject(&json!({"kind":42,"content":"later"}), "bob");
    assert!(runtime.drain_deliveries().is_empty());
}

#[test]
fn encrypted_plan_accepts_the_runtime_signed_publish_without_signing_again() {
    let mut relay = create_mock_relay_service(MockOptions::default());
    let request = json!({"type":"relay.publishEncrypted","id":"p","recipient":mock_pubkey("bob"),"event":{"kind":42,"content":"private"}});
    let plan = relay.plan_relay_operation("panel", &request).unwrap();
    let unsigned = json!({"type":"relay.publish","id":"p","event":request["event"]});
    assert!(execute(&mut relay, &unsigned, &plan, &ApprovalSignal::default()).is_empty());
    assert_eq!(relay.mock.calls(), 0);
    let signed = relay.inject(&json!({"kind":42,"content":"encrypted fixture"}), "alice");
    let publish = json!({"type":"relay.publish","id":"p","event":signed});
    let replies = execute(&mut relay, &publish, &plan, &ApprovalSignal::default());
    assert_eq!(replies[0]["event"], signed);
    assert_eq!(relay.mock.state()["published"], json!([signed]));
}

#[test]
fn retired_subscriptions_drop_pending_replay_without_affecting_other_windows() {
    // NAP-RELAY #2 and NAP-OUTBOX #32 require event delivery to stop at
    // closure. The virtual clock can still hold a replay from before close.
    for domain in ["relay", "outbox"] {
        let options = MockOptions {
            latency_ms: 5,
            ..Default::default()
        };
        let mut service = if domain == "relay" {
            create_mock_relay_service(options)
        } else {
            kehto_mocks::create_mock_outbox_service(options)
        };
        service.inject(&json!({"kind":42,"content":"queued"}), "alice");
        let subscribe = json!({"type":format!("{domain}.subscribe"),"id":"a1","subId":"sub-1","filters":[{"kinds":[42]}]});
        for window in ["caller", "host", "revoked", "replaced", "active"] {
            service.dispatch(window, &subscribe);
        }
        let mut other = subscribe.clone();
        other["subId"] = json!("sub-2");
        service.dispatch("caller", &other);
        let query =
            json!({"type":format!("{domain}.query"),"id":"read","filters":[{"kinds":[42]}]});
        service.dispatch("caller", &query);
        let close = json!({"type":format!("{domain}.close"), "id":"d4", "subId":"sub-1"});
        service.dispatch("caller", &close);
        assert!(service.close_subscription("host", "sub-1", None));
        service.on_capability_revoked("revoked", Some("relay:read"));
        let mut replacement = subscribe;
        replacement["filters"] = json!([{"kinds":[12345]}]);
        service.dispatch("replaced", &replacement);
        let replies = service.mock.advance_by(5);
        let events = replies
            .iter()
            .filter(|m| m.message["type"] == format!("{domain}.event"))
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].window_id, "active");
        assert_eq!(events[1].window_id, "caller");
        assert_eq!(events[1].message["subId"], "sub-2");
        assert!(replies.iter().any(|m| m.message["id"] == "read"));
        assert!(replies.iter().all(|m| match m.window_id.as_str() {
            "caller" =>
                m.message["subId"] != "sub-1" || m.message["type"] == format!("{domain}.closed"),
            "replaced" => m.message["type"] == "relay.eose",
            "active" => true,
            _ => false,
        }));
    }
}
