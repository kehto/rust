use super::dispatch;
use kehto_runtime::ServiceHandler;
use kehto_services::{HostCacheBridge, create_cache_service};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Cache {
    available: bool,
    events: Arc<Mutex<Vec<Value>>>,
}

impl HostCacheBridge for Cache {
    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String> {
        if filters.is_empty() {
            return Err("unavailable".into());
        }
        assert_eq!(filters, [json!({"kinds":[1]})]);
        Ok(self.events.lock().unwrap().clone())
    }

    fn store(&mut self, event: &Value) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        Err("could not flush to disk".into())
    }

    fn is_available(&self) -> bool {
        self.available
    }
}

#[test]
fn one_shot_cache_matches_relay_result_shape_and_emits_eose_even_on_failure() {
    // Same event as packages/services/src/cache-service.test.ts.
    let event = json!({"id":"a".repeat(64),"pubkey":"b".repeat(64),"kind":1,
        "created_at":1,"content":"","tags":[],"sig":"c".repeat(128)});
    let events = Arc::new(Mutex::new(vec![]));
    let mut service = create_cache_service(Cache {
        available: true,
        events: events.clone(),
    });
    assert_eq!(service.descriptor().name, "cache");
    for message in [
        json!({"type":"cache.get","id":"n"}),
        json!({"type":"relay.subscribe"}),
        json!({"type":"relay.publish","event":false}),
        json!({"type":"relay.publish","event":event}),
    ] {
        assert!(dispatch(&mut service, "one", message).is_empty());
    }
    assert_eq!(
        events.lock().unwrap().as_slice(),
        std::slice::from_ref(&event)
    );
    let eose = json!({"type":"relay.eose","subId":"sub"});
    let request = json!({"type":"relay.subscribe","subId":"sub","filters":[{"kinds":[1]}]});
    assert_eq!(
        dispatch(&mut service, "one", request.clone()),
        [
            json!({"type":"relay.event","subId":"sub","result":{"event":event}}),
            eose.clone()
        ]
    );
    for request in [
        json!({"type":"relay.subscribe","subId":"sub"}),
        json!({"type":"relay.subscribe","subId":"sub","filters":[{}],"relay":"wss://groups.example.com"}),
    ] {
        assert_eq!(
            dispatch(&mut service, "one", request),
            std::slice::from_ref(&eose)
        );
    }
    let mut offline = create_cache_service(Cache {
        available: false,
        events,
    });
    assert_eq!(dispatch(&mut offline, "one", request), [eose]);
}

#[derive(Default)]
struct RuntimeCache(Vec<Value>);

impl kehto_runtime::CacheAdapter for RuntimeCache {
    fn is_available(&self) -> bool {
        true
    }

    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String> {
        if filters.is_empty() {
            return Err("unavailable".into());
        }
        Ok(self
            .0
            .iter()
            .filter(|event| {
                filters
                    .iter()
                    .any(|filter| filter["kinds"].as_array().unwrap().contains(&event["kind"]))
            })
            .cloned()
            .collect())
    }

    fn store(&mut self, event: &Value) {
        self.0.push(event.clone());
    }
}

#[test]
fn the_runtime_cache_and_service_implementations_can_be_used_interchangeably() {
    super::check_web_service(create_cache_service(RuntimeCache::default()));

    let mut adapter: Box<dyn kehto_runtime::CacheAdapter> = Box::new(create_cache_service(Cache {
        available: true,
        events: Arc::default(),
    }));
    assert!(adapter.is_available());
    let fixture: Value = serde_json::from_str(include_str!("../relay_web.json")).unwrap();
    // The test cache reports a write failure after saving. The runtime's
    // best-effort contract still makes the event available for the next read.
    adapter.store(&fixture["event"]);
    let stored = adapter.query(&[json!({"kinds":[1]})]).unwrap();
    assert_eq!(stored, [fixture["event"].clone()]);
}
