//! Shared store behavior and web results.
use kehto_mocks::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn shared_store_web() {
    let web: Value = serde_json::from_str(include_str!("web/store.json")).unwrap();
    let store = create_mock_nostr_store();
    let bob = store.query(&[json!({"kinds":[1],"authors":["3952"],"#t":["linux"],"limit":1})]);
    assert_eq!(bob.len(), 1);
    assert_eq!(store.to_result(&bob[0]), web["first"]);
    let alice = mock_pubkey("alice");
    assert_eq!(
        store
            .latest(30000, &alice, Some("distro-maintainers"))
            .unwrap(),
        web["latest"]
    );
    let log = Arc::new(Mutex::new(vec![]));
    let records = log.clone();
    let shared = store.clone();
    let listener = store.on_event(move |e, _| {
        records
            .lock()
            .unwrap()
            .push(shared.get(e["id"].as_str().unwrap()).unwrap())
    });
    let signed = store.publish(&json!({"kind":1,"content":"hello"}), &alice);
    assert_eq!(signed, web["signed"]);
    assert!(!store.add(&signed));
    drop(listener);
    store.publish(&json!({"kind":3}), &alice);
    assert_eq!(*log.lock().unwrap(), [signed]);
    assert_eq!(store.events().len(), MOCK_STORE_EVENTS.len() + 1);
    store.reset();
    assert_eq!(store.events(), *MOCK_STORE_EVENTS);
}

#[test]
fn filters_and_addressable_events() {
    let store = MockNostrStore::new(vec![], 0);
    store.set_time(1000);
    let pk = mock_pubkey("tester");
    for id in ["a", "b", "a"] {
        store.publish(&json!({"kind":30001,"tags":[["d",id]]}), &pk);
    }
    assert_eq!(store.events().len(), 2);
    let event = store.latest(30001, &pk, Some("a")).unwrap();
    assert_eq!(
        store.hints_for(&event),
        FIXTURES["MOCK_FALLBACK_RELAYS"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(event["created_at"], 1);
    assert!(matches_nostr_filter(
        &event,
        &json!({"ids":[event["id"]],"#d":["a"],"since":1,"until":1})
    ));
    for f in [
        json!({"since":2}),
        json!({"until":0}),
        json!({"#d":["b"]}),
        json!({"ids":["z"]}),
    ] {
        assert!(!matches_nostr_filter(&event, &f));
    }
    assert_eq!(
        normalize_filters(&json!([null,{"kinds":[1]}])),
        normalize_filters(&json!({"kinds":[1]}))
    );
    assert_eq!(normalize_filters(&Value::Null), None);
    assert_eq!(store.query(&[json!({}), json!({"limit":1})]).len(), 1);
}
