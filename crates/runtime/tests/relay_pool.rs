//! NAP-RELAY #2 at 9f30b35. The host selector, cache, deadlines and callback
//! ownership are modeled after the web relay query and ACL revocation tests.

use kehto_runtime::{
    ApprovalAnswer, CacheAdapter, PermissionAdapter, PermissionLifetime, PermissionPrincipal,
    RelayHandler, RelayItem, RelayOptions, RelayPoolAdapter, RelayReceiver, RelaySigner,
    RelaySubscriptionHandle, RuntimePermissions,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const HINT: &str = "wss://hint.example/group";
const DEFAULT: &str = "wss://configured.example";
const WINDOW: &str = "window";
const NOW: u64 = 1234567890;

// Signed by nostr-tools finalizeEvent using the disposable scalar 9 from
// kehto/web packages/runtime/src/relay-service-delivery.test.ts.
fn event() -> Value {
    json!({
        "kind":1,"content":"runtime coordinated","tags":[],"created_at":NOW,
        "pubkey":"acd484e2f0c7f65309ad178a9f559abde09796974c57e714c35f110dfc27ccbe",
        "id":"e01af8e602fc4e60e412cc27d3ceaaab21f56c6822178f7a3b07b9c796d467cb",
        "sig":"490b280e1154f3c0ec3fa5e8f1d8f8a612004dd54db73abb8aa8a128331c1e1c00ad87cb8d8b23caca1caea36eed8ae42a93350dd2b20486470a81f1532a64a1"
    })
}

fn addressed() -> Value {
    json!({
        "kind":1,"content":"runtime coordinated","tags":[["p","e".repeat(64)]],"created_at":NOW,
        "pubkey":"acd484e2f0c7f65309ad178a9f559abde09796974c57e714c35f110dfc27ccbe",
        "id":"706d0ec5bd4989f752a00238290bd613be62274850aa631e5149cfc19767df29",
        "sig":"f54fbb54d2863533d45e45db46709bfaacc4d3a1a56cbace49df33b5bf7bc8e200cb64f64a1b0d6e19973289577effafc63df74e5a1fba8a7aec5772d5e06865"
    })
}

struct Signer;
impl RelaySigner for Signer {
    fn sign_event(&mut self, _: &str, template: &Value) -> Result<Value, String> {
        let signed = if template["tags"] == json!([]) {
            event()
        } else {
            addressed()
        };
        for key in ["content", "kind", "tags", "created_at"] {
            assert_eq!(template[key], signed[key]);
        }
        Ok(signed)
    }
}

fn subscription() -> Value {
    json!({"type":"relay.subscribe","id":"request","subId":"feed","filters":[{"kinds":[1]}]})
}

fn query() -> Value {
    json!({"type":"relay.query","id":"q","filters":[{"kinds":[1]}]})
}

fn reader_reply(event: Value) -> Value {
    json!({"type":"relay.event","subId":"feed","result":{"event":event,"sidecar":{"relayHints":[DEFAULT]}}})
}

fn authority() -> Mutex<RuntimePermissions> {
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
            WINDOW,
            PermissionPrincipal::Development {
                target: "http://localhost:5173".into(),
                artifact_hash: hash.clone(),
            },
            &hash,
        )
        .unwrap();
    Mutex::new(permissions)
}

#[derive(Default)]
struct State {
    selected: usize,
    callbacks: Vec<RelayReceiver>,
    urls: Vec<Vec<String>>,
    unsubscribes: usize,
    cached: Vec<Value>,
    reads: usize,
    writes: Vec<Value>,
    publishes: Vec<Value>,
    initial: Vec<RelayItem>,
    unavailable: bool,
    fail: bool,
}

#[derive(Default, Clone)]
struct Pool(Arc<Mutex<State>>);

impl RelayPoolAdapter for Pool {
    fn is_available(&self) -> bool {
        !self.0.lock().unwrap().unavailable
    }

    fn select_relay_tier(&mut self, _: &[Value]) -> Vec<String> {
        self.0.lock().unwrap().selected += 1;
        vec![DEFAULT.into(), DEFAULT.into()]
    }

    fn subscribe_to_relays(
        &mut self,
        urls: &[String],
        filters: &[Value],
        receive: RelayReceiver,
    ) -> Result<RelaySubscriptionHandle, String> {
        assert_eq!(filters, &[json!({"kinds":[1]})]);
        let mut state = self.0.lock().unwrap();
        if state.fail {
            return Err("pool unavailable".into());
        }
        for item in state.initial.clone() {
            receive(item);
        }
        state.urls.push(urls.to_vec());
        state.callbacks.push(receive);
        let trace = self.0.clone();
        Ok(RelaySubscriptionHandle::new(move || {
            trace.lock().unwrap().unsubscribes += 1
        }))
    }

    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        assert_eq!(urls, &[DEFAULT]);
        let mut state = self.0.lock().unwrap();
        if state.fail {
            return Err("publish refused".into());
        }
        state.publishes.push(event.clone());
        Ok(())
    }
}

impl CacheAdapter for Pool {
    fn is_available(&self) -> bool {
        true
    }
    fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> {
        let mut state = self.0.lock().unwrap();
        state.reads += 1;
        Ok(state.cached.clone())
    }
    fn store(&mut self, event: &Value) {
        self.0.lock().unwrap().writes.push(event.clone());
    }
}

impl Pool {
    fn options(&self) -> RelayOptions {
        RelayOptions {
            relay_pool: Some(Box::new(self.clone())),
            cache: Some(Box::new(self.clone())),
            now: Box::new(|| NOW),
            signer: Some(Box::new(Signer)),
            ..Default::default()
        }
    }

    fn send(&self, index: usize, item: RelayItem) -> bool {
        (self.0.lock().unwrap().callbacks[index])(item)
    }
}

fn dispatch(
    handler: &mut RelayHandler,
    message: Value,
    manager: Option<&Mutex<RuntimePermissions>>,
) -> Vec<Value> {
    let mut replies = Vec::new();
    handler
        .handle_message_with_permissions(WINDOW, &message, None, manager, &mut |m| replies.push(m));
    replies
}

#[test]
fn explicit_hint_bypasses_selection_and_unscoped_cache_for_both_read_paths() {
    let pool = Pool::default();
    pool.0.lock().unwrap().cached = vec![addressed()];
    let mut handler = RelayHandler::new(pool.options());
    let manager = authority();
    for mut request in [subscription(), query()] {
        request["relay"] = json!(HINT);
        assert_eq!(dispatch(&mut handler, request.clone(), None).len(), 1);
        assert!(dispatch(&mut handler, request, Some(&manager)).is_empty());
    }
    {
        let state = pool.0.lock().unwrap();
        assert_eq!(state.selected, 0);
        assert_eq!(state.reads, 0);
        assert_eq!(state.urls, vec![vec![HINT], vec![HINT]]);
    }
    for i in 0..2 {
        assert!(pool.send(i, RelayItem::Event(event())));
        assert!(pool.send(i, RelayItem::Eose));
    }
    let responses = handler.poll_with_permissions(None, Some(&manager));
    let result = json!({"event":event(),"sidecar":{"relayHints":[HINT]}});
    assert_eq!(responses.len(), 3);
    assert!(responses.contains(&(
        WINDOW.into(),
        json!({"type":"relay.event","subId":"feed","result":result})
    )));
    assert!(responses.contains(&(
        WINDOW.into(),
        json!({"type":"relay.query.result","id":"q","events":[result]})
    )));
    assert_eq!(pool.0.lock().unwrap().unsubscribes, 1);
    manager.lock().unwrap().cancel_window(WINDOW);
    pool.send(0, RelayItem::Event(addressed()));
    assert!(handler.poll(None).is_empty());
    assert_eq!(pool.0.lock().unwrap().unsubscribes, 2);
    assert!(!pool.send(0, RelayItem::Eose));
}

#[test]
fn synchronous_pool_eose_unsubscribes_and_canonical_query_deduplicates_across_sources() {
    let pool = Pool::default();
    {
        let mut state = pool.0.lock().unwrap();
        state.cached = vec![event()];
        state.initial = vec![
            RelayItem::Event(event()),
            RelayItem::Event(addressed()),
            RelayItem::Eose,
            RelayItem::Eose,
        ];
    }
    let mut handler = RelayHandler::new(pool.options());
    let results = dispatch(&mut handler, query(), None);
    assert_eq!(
        results,
        vec![json!({"type":"relay.query.result","id":"q","events":[
            {"event":event()},{"event":addressed(),"sidecar":{"relayHints":[DEFAULT]}}
        ]})]
    );
    assert!(handler.poll(None).is_empty());
    assert!(!pool.send(0, RelayItem::Event(event())));
    let state = pool.0.lock().unwrap();
    assert_eq!(state.unsubscribes, 1);
    assert_eq!(state.urls, vec![vec![DEFAULT]]);
    assert_eq!(state.writes, [event(), addressed()]);
}

#[test]
fn same_id_replacement_retires_old_callback_and_revocation_ends_new_reader_once() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    assert!(dispatch(&mut handler, subscription(), None).is_empty());
    assert!(pool.send(0, RelayItem::Event(event())));
    assert!(dispatch(&mut handler, subscription(), None).is_empty());
    assert!(!pool.send(0, RelayItem::Eose));
    assert!(handler.poll(None).is_empty());
    handler.reset_service();
    assert!(pool.send(1, RelayItem::Event(event())));
    assert!(pool.send(1, RelayItem::Eose));
    assert!(pool.send(1, RelayItem::Eose));
    let delivered = handler.poll(None);
    assert_eq!(
        delivered,
        vec![
            (WINDOW.into(), reader_reply(event())),
            (WINDOW.into(), json!({"type":"relay.eose","subId":"feed"}))
        ]
    );
    assert!(pool.send(1, RelayItem::Event(addressed())));
    assert_eq!(
        handler.revoke_relay_subscriptions(WINDOW, None),
        vec![json!({"type":"relay.closed","subId":"feed","reason":"denied: relay:read"})]
    );
    assert!(handler.revoke_relay_subscriptions(WINDOW, None).is_empty());
    assert!(handler.poll(None).is_empty());
    assert_eq!(pool.0.lock().unwrap().unsubscribes, 2);
}

#[test]
fn query_and_stream_deadlines_have_distinct_lifetimes() {
    let pool = Pool::default();
    let clock = Arc::new(AtomicU64::new(NOW));
    let now = clock.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(move || now.load(Ordering::Acquire)),
        ..pool.options()
    });
    dispatch(&mut handler, subscription(), None);
    dispatch(&mut handler, query(), None);
    clock.store(NOW + 14, Ordering::Release);
    assert!(handler.poll(None).is_empty());
    clock.store(NOW + 15, Ordering::Release);
    let expired = handler.poll(None);
    assert_eq!(expired.len(), 2);
    assert!(expired.contains(&(WINDOW.into(), json!({"type":"relay.eose","subId":"feed"}))));
    assert!(expired.contains(&(
        WINDOW.into(),
        json!({"type":"relay.query.result","id":"q","events":[]})
    )));
    assert!(handler.poll(None).is_empty());
    assert!(pool.send(0, RelayItem::Event(event())));
    assert!(!pool.send(1, RelayItem::Event(event())));
    assert_eq!(
        handler.poll(None),
        vec![(WINDOW.into(), reader_reply(event()))]
    );
}

#[test]
fn aborted_queries_never_disclose_partial_results() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    let manager = authority();
    dispatch(&mut handler, query(), Some(&manager));
    pool.send(0, RelayItem::Event(event()));
    assert!(handler.poll(None).is_empty());
    manager.lock().unwrap().retire(WINDOW);
    let cancelled =
        json!({"type":"relay.query.result","id":"q","error":"relay authorization cancelled"});
    assert_eq!(handler.poll(None), vec![(WINDOW.into(), cancelled.clone())]);
    dispatch(&mut handler, query(), None);
    assert_eq!(
        handler.revoke_relay_subscriptions(WINDOW, None),
        vec![cancelled]
    );
    assert!(!pool.send(1, RelayItem::Eose));
}

#[test]
fn bounded_pool_queue_reports_overflow_and_refuses_more_production() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(RelayOptions {
        queue_capacity: 1,
        ..pool.options()
    });
    dispatch(&mut handler, subscription(), None);
    assert!(pool.send(0, RelayItem::Event(event())));
    assert!(!pool.send(0, RelayItem::Eose));
    assert!(!pool.send(0, RelayItem::Event(addressed())));
    assert_eq!(
        handler.poll(None),
        vec![(
            WINDOW.into(),
            json!({"type":"relay.closed","subId":"feed","reason":"relay queue full"})
        )]
    );
    assert_eq!(pool.0.lock().unwrap().unsubscribes, 1);
}

#[test]
fn transport_shutdown_and_failure_are_distinct_from_permission_denial() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    pool.0.lock().unwrap().initial = vec![RelayItem::Closed("disconnected".into())];
    assert_eq!(
        dispatch(&mut handler, query(), None)[0]["error"],
        "relay query closed"
    );
    assert_eq!(
        dispatch(&mut handler, subscription(), None)[0]["reason"],
        "disconnected"
    );
    pool.0.lock().unwrap().fail = true;
    assert_eq!(
        dispatch(&mut handler, subscription(), None)[0]["reason"],
        "relay subscription failed"
    );
    assert_eq!(
        dispatch(&mut handler, query(), None)[0]["error"],
        "relay query failed"
    );
    pool.0.lock().unwrap().unavailable = true;
    assert_eq!(
        dispatch(&mut handler, subscription(), None)[0]["type"],
        "relay.eose"
    );
    handler.destroy_window(WINDOW);
    assert!(handler.get_subscriptions().is_empty());
    let marker = pool.0.clone();
    RelaySubscriptionHandle::new(move || marker.lock().unwrap().unsubscribes += 1).unsubscribe();
    assert_eq!(pool.0.lock().unwrap().unsubscribes, 3);
}

#[test]
fn local_publish_fanout_skips_sender_checks_recipient_and_commits_only_on_acceptance() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    for name in [WINDOW, "reader", "other"] {
        handler.handle_message(name, &subscription(), None, &mut |_| {
            panic!("unexpected delivery")
        });
    }
    let recipient = "e".repeat(64);
    handler.register_pubkey("reader", &recipient);
    handler.register_pubkey("other", &recipient);
    handler.register_pubkey("other", "");
    let publish = json!({"type":"relay.publish","id":"p","event":{
        "kind":1,"content":"runtime coordinated","tags":[["p",recipient]],"created_at":NOW
    }});
    pool.0.lock().unwrap().fail = true;
    assert_eq!(
        dispatch(&mut handler, publish.clone(), None)[0]["error"],
        "publish failed"
    );
    pool.0.lock().unwrap().unavailable = true;
    assert_eq!(
        dispatch(&mut handler, publish.clone(), None)[0]["error"],
        "no relay pool available"
    );
    pool.0.lock().unwrap().fail = false;
    pool.0.lock().unwrap().unavailable = false;
    assert_eq!(
        dispatch(&mut handler, publish.clone(), None),
        vec![
            json!({"type":"relay.publish.result","id":"p","ok":true,"eventId":addressed()["id"],"event":addressed()})
        ]
    );
    assert_eq!(
        handler.poll(None),
        vec![(
            "reader".into(),
            json!({"type":"relay.event","subId":"feed","result":{"event":addressed()}})
        )]
    );
    assert_eq!(pool.0.lock().unwrap().publishes, vec![addressed()]);
    assert_eq!(handler.get_buffered_events()[0], addressed());
    assert_eq!(
        dispatch(&mut handler, publish, None)[0]["error"],
        "duplicate: already processed"
    );
}

#[test]
fn query_overflow_discards_every_result_and_releases_the_transport_once() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(RelayOptions {
        max_query_events: 1,
        ..pool.options()
    });
    let error = json!({"type":"relay.query.result","id":"q","error":"relay query limit exceeded"});
    assert!(dispatch(&mut handler, query(), None).is_empty());
    assert!(pool.send(0, RelayItem::Event(event())));
    assert!(pool.send(0, RelayItem::Event(event())));
    assert!(handler.poll(None).is_empty());
    assert!(pool.send(0, RelayItem::Event(addressed())));
    assert_eq!(handler.poll(None), [(WINDOW.into(), error.clone())]);
    assert!(!pool.send(0, RelayItem::Eose));
    assert!(handler.poll(None).is_empty());
    pool.0.lock().unwrap().cached = vec![event(), addressed()];
    assert_eq!(dispatch(&mut handler, query(), None), [error]);
    let state = pool.0.lock().unwrap();
    assert_eq!(state.unsubscribes, 1);
    assert_eq!(state.callbacks.len(), 1);
}

#[test]
fn stream_deduplication_is_bounded_and_zero_disables_it() {
    for (limit, expected) in [(0, 4), (1, 3), (2, 2)] {
        let pool = Pool::default();
        let mut handler = RelayHandler::new(RelayOptions {
            max_recent_event_ids: limit,
            ..pool.options()
        });
        dispatch(&mut handler, subscription(), None);
        for event in [event(), event(), addressed(), event()] {
            assert!(pool.send(0, RelayItem::Event(event)));
        }
        assert_eq!(handler.poll(None).len(), expected);
    }
}

#[test]
fn targeted_echoes_recheck_the_recipient_on_replay_and_coalesce_network_copies() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    let recipient = "e".repeat(64);
    handler.register_pubkey("reader", &recipient);
    handler.handle_message("reader", &subscription(), None, &mut |_| unreachable!());
    let publish = json!({"type":"relay.publish","id":"p","event":{
        "kind":1,"content":"runtime coordinated","tags":[["p",recipient]],"created_at":NOW
    }});
    assert_eq!(dispatch(&mut handler, publish, None)[0]["ok"], true);
    assert!(pool.send(0, RelayItem::Event(addressed())));
    assert_eq!(
        handler.poll(None),
        [(
            "reader".into(),
            json!({"type":"relay.event","subId":"feed","result":{"event":addressed()}})
        )]
    );
    handler.handle_message("other", &subscription(), None, &mut |_| {
        panic!("buffered echo reached a different recipient")
    });
    handler.register_pubkey("other", &recipient);
    let mut replayed = Vec::new();
    handler.handle_message("other", &subscription(), None, &mut |event| {
        replayed.push(event)
    });
    assert_eq!(replayed[0]["result"]["event"], addressed());
}

#[test]
fn retired_or_scoped_readers_do_not_receive_local_echoes() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    handler.handle_message("reader", &subscription(), None, &mut |_| unreachable!());
    let mut scoped = subscription();
    scoped["relay"] = json!(HINT);
    assert!(dispatch(&mut handler, scoped, Some(&authority())).is_empty());
    let publish = json!({"type":"relay.publish","id":"p","event":{
        "kind":1,"content":"runtime coordinated","tags":[],"created_at":NOW
    }});
    handler.handle_message("publisher", &publish, None, &mut |message| {
        assert_eq!(message["ok"], true)
    });
    handler.destroy_window("reader");
    assert!(handler.poll(None).is_empty());
}

#[test]
fn the_cache_does_not_store_malformed_or_off_filter_pool_events() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    dispatch(&mut handler, subscription(), None);
    assert!(pool.send(0, RelayItem::Event(json!({"kind":1}))));
    assert!(pool.send(0, RelayItem::Event(json!({"id":"ignored","kind":0}))));
    assert!(handler.poll(None).is_empty());
    assert!(pool.0.lock().unwrap().writes.is_empty());
}

struct FailedCache;

impl CacheAdapter for FailedCache {
    fn is_available(&self) -> bool {
        true
    }

    fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("cache offline".into())
    }

    fn store(&mut self, _: &Value) {
        panic!("cache writer unavailable")
    }
}

#[test]
fn unavailable_or_unwinding_cache_does_not_interrupt_a_live_reader() {
    for cache in [None, Some(Box::new(FailedCache) as Box<dyn CacheAdapter>)] {
        let pool = Pool::default();
        let mut handler = RelayHandler::new(RelayOptions {
            cache,
            ..pool.options()
        });
        assert!(dispatch(&mut handler, subscription(), None).is_empty());
        for event in [event(), addressed()] {
            assert!(pool.send(0, RelayItem::Event(event.clone())));
            assert_eq!(handler.poll(None), [(WINDOW.into(), reader_reply(event))]);
        }
    }
}

#[test]
fn network_observation_before_publish_acknowledgement_suppresses_duplicate_echo() {
    let pool = Pool::default();
    let mut handler = RelayHandler::new(pool.options());
    handler.handle_message("reader", &subscription(), None, &mut |_| unreachable!());
    assert!(pool.send(0, RelayItem::Event(event())));
    assert_eq!(
        handler.poll(None),
        [("reader".into(), reader_reply(event()))]
    );
    let publish = json!({"type":"relay.publish","id":"p","event":{
        "kind":1,"content":"runtime coordinated","tags":[],"created_at":NOW
    }});
    assert_eq!(dispatch(&mut handler, publish, None)[0]["ok"], true);
    assert!(handler.poll(None).is_empty());
}
