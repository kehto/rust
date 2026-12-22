//! NAP-RELAY #2 at 9f30b35. Delayed responses use the service-owned registration
//! and the same normalization as immediate replies from planned subscriptions.

use std::sync::{Arc, Mutex};

use kehto_runtime::{
    RelayHandler, RelayOperationPlan, RelayOptions, RelayPlanningServiceHandler, RelaySigner,
    ServiceDescriptor, ServiceHandler,
};
use serde_json::{Value, json};

const WINDOW: &str = "window";
const RELAY: &str = "wss://relay.example.com";

fn subscribe() -> Value {
    json!({"type":"relay.subscribe", "id":"a1", "subId":"sub-1", "filters":[{"kinds":[1,4,1059]}]})
}

fn query() -> Value {
    json!({"type":"relay.query", "id":"c3", "filters":[{"kinds":[1,4]}]})
}

fn event() -> Value {
    json!({"id":"abc...","pubkey":"def...","kind":1,"content":"hello world",
        "tags":[],"created_at":1234567890,"sig":"..."})
}

fn delivery() -> Value {
    json!({"type":"relay.event","subId":"sub-1",
        "result":{"event":event(),"sidecar":{"relayHints":[RELAY]}}})
}

#[derive(Default)]
struct Service {
    reader: String,
    closed: Vec<String>,
    immediate: Vec<Value>,
}

impl ServiceHandler for Service {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        assert_eq!(window, WINDOW);
        let id = message["subId"].as_str().unwrap();
        match message["type"].as_str() {
            Some("relay.close") => self.closed.push(id.into()),
            Some("relay.subscribe") => {
                self.reader = id.into();
                for reply in &self.immediate {
                    send(reply.clone());
                }
            }
            _ => panic!("unexpected service operation"),
        }
    }
}

impl RelayPlanningServiceHandler for Service {
    fn plan_relay_operation(&mut self, _: &str, _: &Value) -> Result<RelayOperationPlan, String> {
        Ok(RelayOperationPlan {
            operation: "subscribe".into(),
            relay_urls: Vec::new(),
            local_only: true,
        })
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

impl Service {
    fn dispatch(&mut self, handler: &mut RelayHandler, request: &Value) -> Vec<Value> {
        let mut replies = Vec::new();
        handler.handle_message(WINDOW, request, Some(self), &mut |m| replies.push(m));
        replies
    }

    fn respond(&mut self, handler: &mut RelayHandler, mut response: Value) -> Vec<Value> {
        response["subId"] = json!(self.reader);
        let mut replies = Vec::new();
        handler.receive(WINDOW, &response, Some(self), &mut |m| replies.push(m));
        replies
    }
}

#[test]
fn a_receiver_can_cancel_during_synchronous_local_replay() {
    let mut service = Service {
        immediate: vec![delivery(), json!({"type":"relay.eose","subId":"sub-1"})],
        ..Default::default()
    };
    let message = subscribe();
    let plan = service.plan_relay_operation(WINDOW, &message).unwrap();
    let signal = kehto_runtime::ApprovalSignal::default();
    let mut received = Vec::new();
    service.execute_relay_operation(WINDOW, &message, &plan, &signal, &mut |reply| {
        received.push(reply);
        signal.cancel();
    });
    assert_eq!(received, [delivery()]);
}

#[test]
fn service_pushes_follow_the_subscription_through_eose_then_stop_on_close() {
    let mut handler = RelayHandler::default();
    let mut service = Service::default();
    assert!(service.dispatch(&mut handler, &subscribe()).is_empty());
    handler.receive(
        "other",
        &delivery(),
        Some(&mut service),
        &mut |_| unreachable!(),
    );
    for invalid in [
        json!({"type":"relay.event"}),
        json!({"type":"relay.event","result":{"event":{"kind":1}}}),
        json!({"type":"relay.publish"}),
        json!({"type":"relay.event","result":{"event":{"id":"a","kind":0}}}),
    ] {
        assert!(service.respond(&mut handler, invalid).is_empty());
    }
    let eose = json!({"type":"relay.eose","subId":"sub-1"});
    assert_eq!(
        service.respond(&mut handler, eose.clone()),
        std::slice::from_ref(&eose)
    );
    assert!(service.respond(&mut handler, eose).is_empty());
    assert_eq!(service.respond(&mut handler, delivery()), [delivery()]);
    assert!(service.respond(&mut handler, delivery()).is_empty());
    let closed = json!({"type":"relay.closed","subId":"sub-1","reason":"offline"});
    assert_eq!(service.respond(&mut handler, closed.clone()), [closed]);
    assert!(service.respond(&mut handler, delivery()).is_empty());
    assert_eq!(service.closed, ["sub-1"]);
    assert!(handler.get_subscriptions().is_empty());
}

#[test]
fn synthetic_query_ids_are_private_and_closed_queries_discard_partial_results() {
    let mut handler = RelayHandler::new(RelayOptions {
        random_id: Box::new(|| Some([0; 16])),
        ..Default::default()
    });
    let mut service = Service::default();
    assert!(service.dispatch(&mut handler, &query()).is_empty());
    let id = service.reader.clone();
    assert_ne!(id, "c3");
    assert_eq!(
        service.dispatch(&mut handler, &query())[0]["error"],
        "relay query failed"
    );
    for message in [
        json!({"type":"relay.close","subId":id}),
        json!({"type":"relay.subscribe","subId":id}),
    ] {
        let replies = service.dispatch(&mut handler, &message);
        if message["type"] == "relay.close" {
            assert!(replies.is_empty());
        } else {
            assert_eq!(replies[0]["reason"], "invalid relay subscription");
        }
    }
    assert!(service.respond(&mut handler, delivery()).is_empty());
    assert_eq!(
        service.respond(
            &mut handler,
            json!({"type":"relay.closed","reason":"internal"})
        ),
        [json!({"type":"relay.query.result","id":"c3","error":"relay query closed"})]
    );
    assert_eq!(service.closed, [id]);
    assert!(service.dispatch(&mut handler, &query()).is_empty());
    assert!(service.respond(&mut handler, delivery()).is_empty());
    assert_eq!(
        service.respond(&mut handler, json!({"type":"relay.eose"})),
        [json!({"type":"relay.query.result","id":"c3","events":[delivery()["result"]]})]
    );
    assert_eq!(service.closed.len(), 2);
}

#[test]
fn legacy_carriers_are_normalized_and_warn_once_per_handler() {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let output = warnings.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        warn: Box::new(move |message| output.lock().unwrap().push(message)),
        ..Default::default()
    });
    let mut service = Service::default();
    service.dispatch(&mut handler, &subscribe());
    assert_eq!(service.respond(&mut handler, delivery()), [delivery()]);
    assert!(warnings.lock().unwrap().is_empty());
    for _ in 0..2 {
        service.dispatch(&mut handler, &subscribe());
        let legacy = json!({"type":"relay.event","event":event(),"relay":RELAY});
        assert_eq!(service.respond(&mut handler, legacy), [delivery()]);
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("KEHTO_COMPAT_RELAY_EVENT_CARRIER"));
    assert!(warnings[0].contains("result.event and result.sidecar"));
    assert!(warnings[0].contains("once per relay handler"));
}

#[test]
fn resource_sidecars_require_opt_in_and_only_approved_records_survive() {
    let mut service = Service::default();
    let mut handler = RelayHandler::default();
    service.dispatch(&mut handler, &subscribe());
    let avatar =
        json!({"url":"https://example.com/avatar.png","blob":[137,80,78,71],"mime":"image/png"});
    let mut message = delivery();
    message["result"]["sidecar"]["resources"] =
        json!([avatar, {"url":"https://unapproved.example/image.png"}]);
    assert_eq!(service.respond(&mut handler, message.clone()), [delivery()]);
    let mut handler = RelayHandler::new(RelayOptions {
        allow_resource: Some(Box::new(|window, entry| {
            window == WINDOW && entry["url"] == "https://example.com/avatar.png"
        })),
        ..Default::default()
    });
    service.dispatch(&mut handler, &subscribe());
    let replies = service.respond(&mut handler, message);
    assert_eq!(replies[0]["result"]["event"], event());
    assert_eq!(
        replies[0]["result"]["sidecar"],
        json!({"relayHints":[RELAY],"resources":[avatar]})
    );
}

struct ReadOnly;
impl RelaySigner for ReadOnly {
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        panic!("received events are not re-signed")
    }
}

struct Decryptor;
impl RelaySigner for Decryptor {
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        panic!("received events are not re-signed")
    }

    fn decrypt(&mut self, window: &str, event: &Value) -> Result<String, String> {
        assert_eq!(window, WINDOW);
        let content = event["content"].as_str().unwrap();
        Ok(content.trim_start_matches("NIP44:").into())
    }
}

#[test]
fn encrypted_deliveries_require_successful_decryption_before_forwarding() {
    let mut service = Service::default();
    let mut message = delivery();
    message["result"]["event"]["kind"] = json!(4);
    message["result"]["event"]["content"] = json!("NIP44:hello");
    for signer in [None, Some(Box::new(ReadOnly) as Box<dyn RelaySigner>)] {
        let mut handler = RelayHandler::new(RelayOptions {
            signer,
            ..Default::default()
        });
        service.dispatch(&mut handler, &subscribe());
        assert!(service.respond(&mut handler, message.clone()).is_empty());
    }
    let mut handler = RelayHandler::new(RelayOptions {
        signer: Some(Box::new(Decryptor)),
        ..Default::default()
    });
    service.dispatch(&mut handler, &subscribe());
    let mut wrong = message.clone();
    wrong["result"]["event"]["kind"] = json!(1059);
    wrong["result"]["event"]["content"] = json!("unknown");
    assert!(service.respond(&mut handler, wrong).is_empty());
    let replies = service.respond(&mut handler, message.clone());
    message["result"]["event"]["content"] = json!("hello");
    assert_eq!(replies, [message]);
}

#[test]
fn delayed_query_overflow_terminates_the_subscription_once_with_no_partial_data() {
    let mut service = Service::default();
    let mut handler = RelayHandler::new(RelayOptions {
        max_query_events: 1,
        ..Default::default()
    });
    service.dispatch(&mut handler, &query());
    assert!(service.respond(&mut handler, delivery()).is_empty());
    let mut second = delivery();
    second["result"]["event"]["id"] = json!("xyz...");
    assert_eq!(
        service.respond(&mut handler, second),
        [json!({"type":"relay.query.result","id":"c3","error":"relay query limit exceeded"})]
    );
    assert!(
        service
            .respond(&mut handler, json!({"type":"relay.eose"}))
            .is_empty()
    );
    assert_eq!(service.closed.len(), 1);
}

#[test]
fn immediate_service_delivery_ignores_other_readers_and_messages_after_close() {
    let mut handler = RelayHandler::default();
    let closed = json!({"type":"relay.closed","subId":"sub-1","reason":"offline"});
    let mut service = Service {
        immediate: vec![
            json!({"type":"relay.eose","subId":"other"}),
            closed.clone(),
            delivery(),
        ],
        ..Default::default()
    };
    assert_eq!(service.dispatch(&mut handler, &subscribe()), [closed]);
    assert_eq!(service.closed, ["sub-1"]);
}
