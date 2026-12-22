//! Dynamic host configuration replayed from the web runtime at cce65053.
//! NAP-RELAY #2 at 9f30b35 leaves retention limits to the host.

use kehto_runtime::{
    RelayHandler, RelayOptions, RelayPoolAdapter, RelayReceiver, RelaySigner,
    RelaySubscriptionHandle, Runtime, RuntimeAdapter, RuntimeConfigOverrides, SessionEntry,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct Signer;
impl RelaySigner for Signer {
    fn sign_event(&mut self, window: &str, template: &Value) -> Result<Value, String> {
        assert_eq!(window, "sender");
        let mut signed = template.clone();
        signed["id"] = json!(template["content"].as_str().unwrap().repeat(64));
        Ok(signed)
    }
}

struct Publisher(Arc<AtomicUsize>);
impl RelayPoolAdapter for Publisher {
    fn is_available(&self) -> bool {
        true
    }
    fn select_relay_tier(&mut self, _: &[Value]) -> Vec<String> {
        Vec::new()
    }
    fn subscribe_to_relays(
        &mut self,
        _: &[String],
        _: &[Value],
        _: RelayReceiver,
    ) -> Result<RelaySubscriptionHandle, String> {
        panic!("shell event history must stay local")
    }
    fn publish_to_relays(&mut self, urls: &[String], _: &Value) -> Result<(), String> {
        assert!(urls.is_empty());
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn summarize(reply: Value) -> Value {
    let Some(events) = reply["events"].as_array() else {
        return reply;
    };
    json!({
        "type":reply["type"],
        "id":reply["id"],
        "contents":events.iter().map(|item| &item["event"]["content"]).collect::<Vec<_>>(),
    })
}

#[test]
fn web_config_callback_timing_publication_and_replay_match() {
    let overrides = Arc::new(Mutex::new(RuntimeConfigOverrides::default()));
    let settings = overrides.clone();
    let writes = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        relay: RelayHandler::new(RelayOptions {
            now: Box::new(|| 1_234_567_890),
            signer: Some(Box::new(Signer)),
            relay_pool: Some(Box::new(Publisher(writes.clone()))),
            ..Default::default()
        }),
        get_config_overrides: Some(Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            *settings.lock().unwrap()
        })),
        ..Default::default()
    });
    let token = runtime.register_session(
        SessionEntry::new("sender", "test-napp", "b".repeat(64)).with_domains(["relay"]),
    );
    for line in include_str!("fixtures/config.jsonl").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        *overrides.lock().unwrap() = RuntimeConfigOverrides {
            replay_window_seconds: row["config"]["replayWindowSeconds"].as_u64(),
            ring_buffer_size: row["config"]["ringBufferSize"].as_u64().map(|n| n as usize),
        };
        let request = &row["action"];
        let deliveries = if request.is_string() {
            runtime.inject_event("sync", request)
        } else {
            runtime.handle_bound_message(&token, request)
        };
        let replies: Vec<_> = deliveries
            .into_iter()
            .map(|delivery| {
                assert_eq!(delivery.token, token);
                summarize(delivery.message)
            })
            .collect();
        assert_eq!(json!(replies), row["replies"], "{line}");
        assert_eq!(row["writes"], writes.load(Ordering::SeqCst), "{line}");
        assert_eq!(row["reads"], reads.load(Ordering::SeqCst), "{line}");
    }
}

#[test]
fn shrinking_the_ring_never_exceeds_host_limits_or_changes_query_caps() {
    let size = Arc::new(Mutex::new(None));
    let current = size.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        relay: RelayHandler::new(RelayOptions {
            ring_buffer_size: 2,
            max_query_events: 2,
            ..Default::default()
        }),
        get_config_overrides: Some(Box::new(move || RuntimeConfigOverrides {
            ring_buffer_size: *current.lock().unwrap(),
            ..Default::default()
        })),
        ..Default::default()
    });
    let token = runtime.register_session(
        SessionEntry::new("reader", "test-napp", "b".repeat(64)).with_domains(["relay"]),
    );
    let query = json!({"type":"relay.query","id":"q","filters":[{"kinds":[29000]}]});
    let history = |runtime: &mut Runtime| {
        summarize(
            runtime
                .handle_bound_message(&token, &query)
                .remove(0)
                .message,
        )
    };
    *size.lock().unwrap() = Some(3);
    for value in 1..=3 {
        runtime.inject_event("sync", &json!(value));
    }
    assert_eq!(history(&mut runtime)["error"], "relay query limit exceeded");
    *size.lock().unwrap() = Some(1);
    runtime.inject_event("sync", &json!(4));
    assert_eq!(history(&mut runtime)["contents"], json!(["4"]));
    *size.lock().unwrap() = None;
    for value in 5..=6 {
        runtime.inject_event("sync", &json!(value));
    }
    assert_eq!(history(&mut runtime)["contents"], json!(["5", "6"]));

    let subscribe =
        json!({"type":"relay.subscribe","id":"s","subId":"news","filters":[{"kinds":[29000]}]});
    runtime.handle_bound_message(&token, &subscribe);
    *size.lock().unwrap() = Some(0);
    let live = runtime.inject_event("sync", &json!(7));
    assert_eq!(live[0].message["result"]["event"]["content"], "7");
    assert_eq!(history(&mut runtime)["contents"], json!([]));
}
