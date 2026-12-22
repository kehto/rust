//! Vectors run against kehto/web cce65053 packages/runtime/dist/index.js.

use kehto_runtime::{
    EventBuffer, RING_BUFFER_SIZE, RelayEventCarrier, RelayEventResult, create_event_buffer,
    create_relay_event_result, create_relay_event_result_with_hints, is_shell_kind_query,
    matches_any_filter, matches_filter, relay_event_result_from_carrier,
};
use serde_json::{Value, json};

fn note() -> Value {
    json!({
        "id":"abc123","pubkey":"def456","kind":1,"created_at":1234567890,
        "content":"hello world","tags":[["t","rust"],["t","kehto"],["e","note"],["p","peer"]]
    })
}

#[test]
fn filters_match_prefixes_inclusive_times_and_tag_intersections() {
    let event = note();
    let cases = [
        (json!({}), true),
        (json!({"ids":["abc"]}), true),
        (json!({"ids":["x","abc"]}), true),
        (json!({"ids":[]}), false),
        (json!({"authors":["d"]}), true),
        (json!({"authors":["z"]}), false),
        (json!({"kinds":[1,2]}), true),
        (json!({"kinds":[0]}), false),
        (json!({"since":1234567890,"until":1234567890}), true),
        (json!({"since":1234567891}), false),
        (json!({"until":1234567889}), false),
        (json!({"#t":["other","kehto"],"#p":["peer"]}), true),
        (json!({"#e":["other"]}), false),
        (json!({"limit":0,"search":"unknown"}), true),
        (
            json!({"kinds":[1],"authors":["def"],"ids":["abc"],"#p":["peer"],"#e":["note"]}),
            true,
        ),
    ];
    for (filter, expected) in cases {
        assert_eq!(matches_filter(&event, &filter), expected, "{filter}");
    }
    assert!(matches_any_filter(&event, &[]));
    assert!(matches_any_filter(
        &event,
        &[json!({"ids":[]}), json!({"authors":["def"]})]
    ));
    assert!(!matches_any_filter(&event, &[json!({"kinds":[7]})]));
}

#[test]
fn malformed_filter_values_fail_closed() {
    for filter in [
        json!(false),
        json!({"ids":1}),
        json!({"#t":"rust"}),
        json!({"since":[]}),
    ] {
        assert!(!matches_filter(&note(), &filter));
    }
    assert!(!matches_filter(&json!(null), &json!({})));
}

#[test]
fn only_exclusively_local_kinds_skip_the_network() {
    assert!(is_shell_kind_query(&[
        json!({"kinds":[29000]}),
        json!({"kinds":[29999]})
    ]));
    assert!(!is_shell_kind_query(&[json!({"kinds":[29000,30000]})]));
    assert!(!is_shell_kind_query(&[json!({"authors":["abc"]})]));
    assert!(!is_shell_kind_query(&[]));
}

#[test]
fn read_result_preserves_event_bytes_and_orders_unique_observations() {
    let event = note();
    let resources =
        json!([{"url":"https://example.com/avatar.png","blob":"iVBORw0KGgo=","mime":"image/png"}]);
    let first = "wss://relay.example.com";
    let second = "wss://b.example.com";
    let sidecar = json!({"relayHints":[first,"",null,first,second],"resources":resources});
    let normalized =
        json!({"event":event,"sidecar":{"relayHints":[first,second],"resources":resources}});
    assert_eq!(
        create_relay_event_result(event.clone(), Some(sidecar.clone())),
        normalized
    );
    let canonical =
        json!({"result":{"event":event,"sidecar":sidecar},"event":{"kind":4},"relay":"x"});
    assert_eq!(
        relay_event_result_from_carrier(&canonical),
        Some(normalized.clone())
    );
    let typed: RelayEventResult = serde_json::from_value(normalized.clone()).unwrap();
    assert_eq!(typed.event, event);
    assert_eq!(serde_json::to_value(typed).unwrap(), normalized);
    let carrier: RelayEventCarrier = serde_json::from_value(canonical).unwrap();
    assert_eq!(carrier.result.unwrap()["event"], event);

    let legacy = json!({"event":event,"relay":first,"resources":resources});
    assert_eq!(
        relay_event_result_from_carrier(&legacy),
        Some(json!({"event":event,"sidecar":{"relayHints":[first],"resources":resources}}))
    );
    assert_eq!(
        relay_event_result_from_carrier(&json!({"result":{},"event":event,"sidecar":sidecar})),
        Some(normalized)
    );
    assert_eq!(relay_event_result_from_carrier(&json!({"result":{}})), None);
}

#[test]
fn omit_empty_sidecars_and_empty_hint_lists() {
    let event = json!({"kind":1});
    for empty in [json!({}), json!({"relayHints":["",false],"resources":[]})] {
        assert_eq!(
            create_relay_event_result(event.clone(), Some(empty)),
            json!({"event":event})
        );
    }
    assert_eq!(
        create_relay_event_result_with_hints(event.clone(), &[]),
        json!({"event":event})
    );
    let relay = "wss://relay.example.com";
    assert_eq!(
        create_relay_event_result_with_hints(event.clone(), &[relay.into(), relay.into()]),
        json!({"event":event,"sidecar":{"relayHints":[relay]}})
    );
}

#[test]
fn ring_bounded_replay_size_and_live_delivery_are_independent() {
    let mut buffer = EventBuffer::default();
    for id in 0..=RING_BUFFER_SIZE {
        buffer.push(json!({"id":id}));
    }
    assert_eq!(buffer.get_buffered_events().len(), 100);
    assert_eq!(buffer.get_buffered_events()[0]["id"], 1);
    buffer.set_buffer_size(2);
    assert_eq!(buffer.get_buffered_events()[0]["id"], 99);
    buffer.clear();
    assert!(buffer.get_buffered_events().is_empty());
    assert!(create_event_buffer(None).get_buffered_events().is_empty());

    let mut buffer = create_event_buffer(Some(0));
    buffer.subscribe("a:b", "c", vec![json!({"kinds":[1]})]);
    buffer.subscribe("a", "b:c", vec![]);
    buffer.subscribe("x", "other", vec![json!({"kinds":[4]})]);
    buffer.subscribe("absent", "gone", vec![]);
    assert_eq!(buffer.get_subscriptions().len(), 4);
    let delivered = buffer.buffer_and_deliver(note(), Some("a"), |entry, target| {
        assert_eq!(target, Some("peer"));
        entry.window_id != "absent"
    });
    assert_eq!(
        delivered,
        vec![(
            "a:b".into(),
            json!({"type":"relay.event","subId":"c","result":{"event":note()}})
        )]
    );
    assert!(buffer.get_buffered_events().is_empty());
    buffer.close("a:b", "c");
    buffer.close("a:b", "c");
    assert_eq!(buffer.get_subscriptions().len(), 3);
    assert!(
        buffer
            .deliver_to_subscriptions(&note(), None, |_, _| false)
            .is_empty()
    );
}

#[test]
fn remote_planning_distinguishes_validation_from_transport() {
    use kehto_runtime::{RELAY_SERVICE_UNAVAILABLE, relay_plan_failure_reason};
    for message in ["too many relays", "invalid relay destination"] {
        assert_eq!(relay_plan_failure_reason(message), message);
    }
    for message in ["disconnected", "denied"] {
        assert_eq!(
            relay_plan_failure_reason(message),
            RELAY_SERVICE_UNAVAILABLE
        );
    }
}
