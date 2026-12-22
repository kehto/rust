//! Shell-local event replay and wire routing, based on the web runtime at cce65053.

use kehto_runtime::{RelayHandler, RelayOptions, create_relay_handler};
use serde_json::{Value, json};

fn request(handler: &mut RelayHandler, message: Value) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.handle_message("window", &message, None, &mut |m| replies.push(m));
    replies
}

#[test]
fn shell_injection_records_topic_payload_and_only_addresses_active_readers() {
    let mut relay = create_relay_handler(RelayOptions {
        now: Box::new(|| 1_234_567_890),
        random_id: Box::new(|| Some([0xab; 16])),
        ..Default::default()
    });
    let filters = json!([{"kinds":[29000],"#t":["theme"]}]);
    let message = json!({"type":"relay.subscribe","id":"a1","subId":"news","filters":filters});
    assert_eq!(
        request(&mut relay, message.clone()),
        vec![json!({"type":"relay.eose","subId":"news"})]
    );
    assert!(relay.inject_event("other", json!({})).is_empty());
    let event = json!({
        "kind":29000,"created_at":1234567890, "id":format!("{}{}","ab".repeat(16),"0".repeat(32)),
        "pubkey":"0".repeat(64), "sig":"0".repeat(128), "tags":[["t","theme"]],"content":"{\"dark\":true}"
    });
    let output = json!({"type":"relay.event","subId":"news","result":{"event":event}});
    assert_eq!(
        relay.inject_event("theme", json!({"dark":true})),
        vec![("window".into(), output.clone())]
    );
    assert_eq!(relay.get_buffered_events().len(), 2);
    relay.set_buffer_size(1);
    assert_eq!(relay.get_buffered_events()[0], event);
    let query = json!({"type":"relay.query","id":"query","filters":filters});
    assert_eq!(
        request(&mut relay, query),
        vec![json!({"type":"relay.query.result","id":"query","events":[{"event":event}]})]
    );
    assert_eq!(
        request(&mut relay, message),
        vec![output, json!({"type":"relay.eose","subId":"news"})]
    );
    assert_eq!(relay.get_subscriptions().len(), 1);
    let close = json!({"type":"relay.close","id":"end","subId":"news"});
    for _ in 0..2 {
        assert_eq!(
            request(&mut relay, close.clone()),
            vec![json!({"type":"relay.closed","subId":"news","message":""})]
        );
    }
    assert!(
        relay
            .inject_event("theme", json!({"dark":false}))
            .is_empty()
    );
    relay.clear();
    assert!(relay.get_buffered_events().is_empty());
    assert!(relay.get_subscriptions().is_empty());
}

#[test]
fn a_host_without_entropy_never_reuses_a_fixed_identifier() {
    let mut relay = RelayHandler::new(RelayOptions {
        random_id: Box::new(|| None),
        ..Default::default()
    });
    assert!(relay.inject_event("topic", json!({})).is_empty());
    assert!(relay.get_buffered_events().is_empty());
    let query = json!({"type":"relay.query","id":"q","filters":[]});
    assert_eq!(
        request(&mut relay, query),
        vec![json!({"type":"relay.query.result","id":"q","error":"relay query failed"})]
    );
}

#[test]
fn rejection_keeps_correlation_and_drops_reverse_direction_or_unknown_types() {
    let mut relay = RelayHandler::default();
    for message_type in [
        "relay.closed",
        "relay.eose",
        "relay.event",
        "relay.query.result",
        "relay.other",
    ] {
        assert!(request(&mut relay, json!({"type":message_type})).is_empty());
    }
    for (fields, reason) in [
        (json!({"filters":[null]}), "invalid relay subscription"),
        (
            json!({"filters":{"kinds":[1]}}),
            "invalid relay subscription",
        ),
        (json!({"relay":true}), "invalid relay destination"),
        (
            json!({"filters":[]}),
            "relay adapter requires explicit planned execution",
        ),
    ] {
        let mut message = fields;
        message["type"] = json!("relay.subscribe");
        message["subId"] = json!("s");
        assert_eq!(
            request(&mut relay, message),
            vec![json!({"type":"relay.closed","subId":"s","reason":reason})]
        );
    }
    let query = json!({"type":"relay.query","id":"req","filters":4});
    assert_eq!(
        request(&mut relay, query),
        vec![json!({"type":"relay.query.result","id":"req","error":"invalid relay query"})]
    );
    let query = json!({"type":"relay.query","id":"q","filters":[]});
    assert_eq!(
        request(&mut relay, query),
        vec![json!({"type":"relay.query.result","id":"q","events":[]})]
    );
    let msg = json!({"type":"relay.publish","id":"p","event":{"kind":1}});
    assert_eq!(
        request(&mut relay, msg)[0]["error"],
        "relay operation requires explicit planned execution"
    );
}

#[test]
fn oversized_approval_snapshots_never_reach_a_planner() {
    let mut handler = RelayHandler::default();
    let mut nested = json!(1);
    for _ in 0..33 {
        nested = json!({"field":nested});
    }
    let message = json!({"type":"relay.query","filters":[nested],"id":"q"});
    assert_eq!(
        request(&mut handler, message),
        [json!({"type":"relay.query.result","id":"q","error":"invalid relay query"})]
    );
}
