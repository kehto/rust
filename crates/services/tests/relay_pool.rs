//! Lifecycle checks for the NAP-RELAY pool and coordinated cache adapters.

use std::sync::{Arc, Mutex};

use kehto_runtime::{
    ApprovalSignal, RelayItem, RelayPlanningServiceHandler, RelayPoolAdapter, RelayReceiver,
    RelaySubscriptionHandle, ServiceHandler,
};
use kehto_services::{
    CacheServiceOptions, CoordinatedRelayOptions, RelayCallback, RelayDelivery,
    RelayPoolServiceOptions, create_coordinated_relay, create_relay_pool_service,
};
use serde_json::{Value, json};

#[derive(Default)]
struct Record {
    selections: Vec<Vec<Value>>,
    subscriptions: Vec<(Vec<String>, bool)>,
    callbacks: Vec<RelayCallback>,
    cancelled: Vec<usize>,
    publishes: Vec<(Vec<String>, Value)>,
    initial: Vec<RelayDelivery>,
    offline: bool,
    invalid_tier: bool,
    connect_failure: bool,
    publish_failure: Option<String>,
    cancel_on_availability: Option<ApprovalSignal>,
    cancel_on_publish: Option<ApprovalSignal>,
    cancel_on_store: Option<ApprovalSignal>,
    cached: Vec<Value>,
    reads: usize,
    cache_offline: bool,
    cache_error: bool,
}

#[derive(Default, Clone)]
struct Host(Arc<Mutex<Record>>);

impl Host {
    fn emit(&self, n: usize, item: RelayDelivery) -> bool {
        self.0.lock().unwrap().callbacks[n](item)
    }
}

impl RelayPoolServiceOptions for Host {
    fn subscribe(
        &mut self,
        filters: &[Value],
        callback: RelayCallback,
        urls: &[String],
        from_hint: bool,
    ) -> Result<RelaySubscriptionHandle, String> {
        assert_eq!(filters, &[json!({"kinds":[1]})]);
        let mut state = self.0.lock().unwrap();
        if state.connect_failure {
            return Err("private backend details".into());
        }
        for item in state.initial.drain(..) {
            callback(item);
        }
        let id = state.callbacks.len();
        state.subscriptions.push((urls.to_vec(), from_hint));
        state.callbacks.push(callback);
        let host = self.clone();
        Ok(RelaySubscriptionHandle::new(move || {
            host.0.lock().unwrap().cancelled.push(id)
        }))
    }

    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        state.publishes.push((urls.to_vec(), event.clone()));
        if let Some(signal) = state.cancel_on_publish.take() {
            signal.cancel();
        }
        state.publish_failure.clone().map_or(Ok(()), Err)
    }

    fn select_relay_tier(&mut self, filters: &[Value]) -> Vec<String> {
        let mut state = self.0.lock().unwrap();
        state.selections.push(filters.to_vec());
        if state.invalid_tier {
            return vec!["https://invalid.example".into()];
        }
        vec![
            " wss://selected.test ".into(),
            "wss://selected.test".into(),
            String::new(),
        ]
    }

    fn is_available(&self) -> bool {
        let mut state = self.0.lock().unwrap();
        if let Some(signal) = state.cancel_on_availability.take() {
            signal.cancel();
        }
        !state.offline
    }
}

impl CacheServiceOptions for Host {
    fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> {
        let mut state = self.0.lock().unwrap();
        state.reads += 1;
        if state.cache_error {
            return Err("offline".into());
        }
        Ok(state.cached.clone())
    }
    fn store(&mut self, event: &Value) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        if state.cache_error {
            return Err("quota".into());
        }
        state.cached.push(event.clone());
        if let Some(signal) = state.cancel_on_store.take() {
            signal.cancel();
        }
        Ok(())
    }
    fn is_available(&self) -> bool {
        !self.0.lock().unwrap().cache_offline
    }
}

fn handle(service: &mut dyn ServiceHandler, w: &str, m: Value) -> Vec<Value> {
    let mut replies = vec![];
    service.handle_message(w, &m, &mut |m| replies.push(m));
    replies
}

fn drain(service: &mut dyn ServiceHandler) -> Vec<(String, Value)> {
    let mut replies = vec![];
    service.drain_messages(&mut |w, m| replies.push((w.into(), m)));
    replies
}

fn subscribe(id: &str) -> Value {
    json!({"type":"relay.subscribe","id":"r","subId":id,"filters":[{"kinds":[1]}]})
}

fn event(id: &str) -> Value {
    json!({"id":id,"kind":1,"content":"note","tags":[]})
}

#[test]
fn scoped_subscription_uses_one_exact_url_and_accepts_only_matching_events() {
    let host = Host::default();
    let mut service = create_relay_pool_service(host.clone());
    assert_eq!(service.descriptor().name, "relay-pool");
    let mut m = subscribe("feed");
    m["relay"] = json!("wss://groups.example/notes");
    host.0.lock().unwrap().initial = vec![
        RelayDelivery::event(json!({"kind":2})),
        RelayDelivery::Event {
            event: event("1"),
            observed_relay_urls: Some(vec!["wss://observed.test".into()]),
        },
        RelayDelivery::Eose,
        RelayDelivery::Eose,
    ];
    let got = handle(&mut service, "w", m);
    assert_eq!(
        got,
        [
            json!({"type":"relay.event","subId":"feed","result":{"event":event("1"),"sidecar":{"relayHints":["wss://observed.test"]}}}),
            json!({"type":"relay.eose","subId":"feed"}),
        ]
    );
    assert!(host.0.lock().unwrap().selections.is_empty());
    assert_eq!(
        host.0.lock().unwrap().subscriptions,
        [(vec!["wss://groups.example/notes".into()], true)]
    );
    assert!(host.emit(0, RelayDelivery::event(event("2"))));
    assert_eq!(
        drain(&mut service),
        [(
            "w".into(),
            json!({"type":"relay.event","subId":"feed","result":{"event":event("2"),"sidecar":{"relayHints":["wss://groups.example/notes"]}}})
        )]
    );
}

#[test]
fn every_generation_has_a_private_queue_and_a_single_unsubscribe() {
    let host = Host::default();
    let mut service = create_relay_pool_service(host.clone());
    for (w, sub) in [("a:b", "s"), ("a", "b:s"), ("a", "other")] {
        assert!(handle(&mut service, w, subscribe(sub)).is_empty());
    }
    assert!(host.emit(1, RelayDelivery::event(event("old"))));
    handle(&mut service, "a", subscribe("b:s"));
    assert!(!host.emit(1, RelayDelivery::Eose));
    assert!(drain(&mut service).is_empty());
    handle(
        &mut service,
        "a",
        json!({"type":"relay.close","subId":"other"}),
    );
    service.on_capability_revoked("a", Some("relay:write"));
    assert!(host.emit(3, RelayDelivery::Eose));
    service.on_capability_revoked("a", Some("relay:read"));
    assert!(!host.emit(3, RelayDelivery::Eose));
    service.on_window_destroyed("a");
    assert!(host.emit(0, RelayDelivery::Eose));
    assert_eq!(
        drain(&mut service),
        [("a:b".into(), json!({"type":"relay.eose","subId":"s"}))]
    );
    service.on_permission_revoked("a:b");
    handle(&mut service, "w", subscribe("s"));
    service.on_capability_revoked("w", None);
    handle(&mut service, "w", subscribe("s"));
    service.on_unregistered();
    drop(service);
    assert_eq!(host.0.lock().unwrap().cancelled, [1, 2, 3, 0, 4, 5]);
}

#[test]
fn coordinated_reads_deduplicate_cache_and_live_results_and_emit_one_eose() {
    let host = Host::default();
    host.0.lock().unwrap().cached = vec![event("cached"), json!({"kind":2})];
    let mut opts = CoordinatedRelayOptions::new(host.clone(), host.clone());
    opts.eose_timeout_ms = 0;
    let mut service = create_coordinated_relay(opts);
    assert_eq!(service.descriptor().name, "relay");
    assert_eq!(
        handle(&mut service, "w", subscribe("s")),
        [
            json!({"type":"relay.event","subId":"s","result":{"event":event("cached")}}),
            json!({"type":"relay.eose","subId":"s"}),
        ]
    );
    assert_eq!(
        host.0.lock().unwrap().selections,
        [vec![json!({"kinds":[1]})]]
    );
    assert_eq!(
        host.0.lock().unwrap().subscriptions,
        [(vec!["wss://selected.test".into()], false)]
    );
    host.emit(0, RelayDelivery::event(event("cached")));
    host.emit(0, RelayDelivery::event(event("new")));
    host.emit(0, RelayDelivery::Eose);
    let replies = drain(&mut service);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].1["result"]["event"], event("new"));
    assert_eq!(host.0.lock().unwrap().cached.last(), Some(&event("new")));
    let mut scoped = subscribe("room");
    scoped["relay"] = json!("wss://explicit.test");
    assert_eq!(
        handle(&mut service, "w", scoped),
        [json!({"type":"relay.eose","subId":"room"})]
    );
    assert_eq!(host.0.lock().unwrap().reads, 1);
    assert!(host.0.lock().unwrap().subscriptions[1].1);
}

#[test]
fn offline_and_failed_backends_do_not_leave_live_handles() {
    let host = Host::default();
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    host.0.lock().unwrap().offline = true;
    host.0.lock().unwrap().cache_error = true;
    assert_eq!(
        handle(&mut service, "w", subscribe("s")),
        [json!({"type":"relay.eose","subId":"s"})]
    );
    let publish = json!({"type":"relay.publish","id":"p","event":event("id")});
    assert_eq!(
        handle(&mut service, "w", publish.clone()),
        [
            json!({"type":"relay.publish.result","id":"p","ok":false,"error":"no relay pool available"})
        ]
    );
    host.0.lock().unwrap().offline = false;
    host.0.lock().unwrap().connect_failure = true;
    assert_eq!(
        handle(&mut service, "w", subscribe("s")),
        [json!({"type":"relay.closed","subId":"s","reason":"relay subscription failed"})]
    );
    assert!(
        handle(&mut service, "w", publish)[0]["ok"]
            .as_bool()
            .unwrap()
    );
    assert!(host.0.lock().unwrap().cached.is_empty());
    assert!(host.0.lock().unwrap().subscriptions.is_empty());
}

#[test]
fn invalid_scoped_replacement_and_queue_overflow_fail_closed() {
    let host = Host::default();
    let mut service = create_relay_pool_service(host.clone());
    handle(&mut service, "w", subscribe("s"));
    let mut scoped = subscribe("s");
    for url in ["wss://127.0.0.1", "https://not-a-relay.example"] {
        scoped["relay"] = json!(url);
        assert_eq!(
            handle(&mut service, "w", scoped.clone())[0]["reason"],
            "invalid relay destination"
        );
    }
    assert!(!host.emit(0, RelayDelivery::Eose));
    handle(&mut service, "w", subscribe("full"));
    assert!((0..2000).any(|_| !host.emit(1, RelayDelivery::Eose)));
    assert_eq!(
        drain(&mut service),
        [(
            "w".into(),
            json!({"type":"relay.closed","subId":"full","reason":"relay queue full"})
        )]
    );
    assert!(!host.emit(1, RelayDelivery::Eose));
    assert!(handle(&mut service, "w", json!({"type":"relay.unknown"})).is_empty());
    assert!(handle(&mut service, "w", json!({"type":"relay.subscribe"})).is_empty());
}

#[test]
fn a_boxed_reference_handler_executes_the_same_plan_without_selecting_twice() {
    for cached in [false, true] {
        let host = Host::default();
        let mut service: Box<dyn ServiceHandler> = if cached {
            Box::new(create_coordinated_relay(CoordinatedRelayOptions::new(
                host.clone(),
                host.clone(),
            )))
        } else {
            Box::new(create_relay_pool_service(host.clone()))
        };
        assert!(kehto_runtime::is_relay_planning_service_handler(
            &mut service
        ));
        let message = subscribe("notes");
        let planner = service.relay_planner().unwrap();
        assert!(planner.plan_relay_operation_async("w", &message).is_none());
        let plan = planner.plan_relay_operation("w", &message).unwrap();
        assert_eq!(plan.relay_urls, ["wss://selected.test"]);
        {
            let mut state = host.0.lock().unwrap();
            assert!(state.subscriptions.is_empty());
            assert_eq!(state.reads, 0);
            // Host discovery changed while the original plan awaited approval.
            state.invalid_tier = true;
        }
        let signal = ApprovalSignal::default();
        planner.execute_relay_operation("w", &message, &plan, &signal, &mut |_| {
            panic!("the pool has no immediate events")
        });
        {
            let state = host.0.lock().unwrap();
            assert_eq!(state.selections.len(), 1);
            assert_eq!(state.subscriptions, [(plan.relay_urls, false)]);
            assert_eq!(state.reads, usize::from(cached));
        }
        assert!(host.emit(0, RelayDelivery::Eose));
        assert_eq!(drain(&mut service)[0].1["subId"], "notes");
        signal.cancel();
        assert!(!host.emit(0, RelayDelivery::Eose));
        assert!(drain(&mut service).is_empty());
        assert_eq!(host.0.lock().unwrap().cancelled, [0]);
    }
}

#[test]
fn publish_executes_frozen_tier_and_only_caches_after_success() {
    let host = Host::default();
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    let m =
        json!({"type":"relay.publish","id":"p","event":event("ev"),"relay":"wss://untrusted.test"});
    let plan = service.plan_relay_operation("w", &m).unwrap();
    assert_eq!(plan.operation, "publish");
    assert_eq!(plan.relay_urls, ["wss://selected.test"]);
    assert!(!plan.local_only);
    assert_eq!(host.0.lock().unwrap().selections, [Vec::<Value>::new()]);
    host.0.lock().unwrap().invalid_tier = true;
    let mut replies = vec![];
    service.execute_relay_operation("w", &m, &plan, &ApprovalSignal::default(), &mut |m| {
        replies.push(m)
    });
    service.execute_relay_operation(
        "w",
        &json!({"type":"relay.unrecognized"}),
        &plan,
        &ApprovalSignal::default(),
        &mut |m| replies.push(m),
    );
    assert_eq!(
        replies,
        [
            json!({"type":"relay.publish.result","id":"p","ok":true,"event":event("ev"),"eventId":"ev"})
        ]
    );
    assert_eq!(
        host.0.lock().unwrap().publishes,
        [(plan.relay_urls, event("ev"))]
    );
    assert_eq!(
        handle(&mut service, "w", m.clone())[0]["error"],
        "invalid relay destination"
    );
    host.0.lock().unwrap().invalid_tier = false;
    let encrypted = json!({"type":"relay.publishEncrypted","id":"e","event":event("ciphertext")});
    let query = json!({"type":"relay.query","id":"q","filters":[{}]});
    assert_eq!(
        service.plan_relay_operation("w", &query).unwrap().operation,
        "query"
    );
    host.0.lock().unwrap().publish_failure = Some("relay refused".into());
    assert_eq!(
        handle(&mut service, "w", encrypted),
        [
            json!({"type":"relay.publishEncrypted.result","id":"e","ok":false,"error":"relay refused"})
        ]
    );
    host.0.lock().unwrap().publish_failure = Some(String::new());
    assert_eq!(handle(&mut service, "w", m)[0]["error"], "publish failed");
    assert_eq!(
        handle(&mut service, "w", json!({"type":"relay.publish"}))[0]["error"],
        "invalid event"
    );
    assert_eq!(host.0.lock().unwrap().cached, [event("ev")]);
}

struct Adapter;

impl RelayPoolAdapter for Adapter {
    fn is_available(&self) -> bool {
        true
    }
    fn select_relay_tier(&mut self, _: &[Value]) -> Vec<String> {
        vec!["wss://relay.example".into()]
    }
    fn subscribe_to_relays(
        &mut self,
        urls: &[String],
        _: &[Value],
        send: RelayReceiver,
    ) -> Result<RelaySubscriptionHandle, String> {
        assert_eq!(urls, ["wss://relay.example"]);
        send(RelayItem::Event(event("a")));
        send(RelayItem::Eose);
        send(RelayItem::Closed("done".into()));
        Ok(RelaySubscriptionHandle::new(|| {}))
    }
    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        assert_eq!(urls, ["wss://relay.example"]);
        assert_eq!(event["id"], "a");
        Ok(())
    }
}

#[test]
fn runtime_adapter_works_as_a_service_without_a_second_transport() {
    let mut service = create_relay_pool_service(Adapter);
    let replies = handle(&mut service, "w", subscribe("s"));
    assert_eq!(replies[0]["result"]["event"], event("a"));
    assert_eq!(replies[1]["type"], "relay.eose");
    assert_eq!(
        replies[2],
        json!({"type":"relay.closed","subId":"s","reason":"done"})
    );
    let publish = json!({"type":"relay.publish","id":"p","event":event("a")});
    assert_eq!(handle(&mut service, "w", publish)[0]["ok"], true);
}

#[test]
fn external_delivery_wakes_once_per_burst_and_retired_callbacks_go_quiet() {
    use kehto_runtime::{Runtime, RuntimeAdapter, SessionEntry};
    let (wake, woken) = std::sync::mpsc::channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
        ..Default::default()
    });
    let host = Host::default();
    runtime.register_service("relay", create_relay_pool_service(host.clone()));
    runtime
        .register_session(SessionEntry::new("w", "reader", "a".repeat(64)).with_domains(["relay"]));
    assert!(runtime.handle_message("w", &subscribe("feed")).is_empty());
    let callback = host.0.lock().unwrap().callbacks.remove(0);
    assert!(callback(RelayDelivery::Eose));
    assert!(callback(RelayDelivery::Eose));
    assert_eq!(woken.try_iter().count(), 1);
    let replies = runtime.poll();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].message["type"], "relay.eose");
    assert!(callback(RelayDelivery::Eose));
    assert_eq!(woken.try_iter().count(), 1);
    runtime.unregister_service("relay");
    assert!(!callback(RelayDelivery::Eose));
    assert!(woken.try_recv().is_err());
}

#[test]
fn native_pool_can_also_serve_planned_outbox_reads_and_publishes() {
    use kehto_services::{
        OutboxRouter, RelayPoolOutboxRouterOptions, create_relay_pool_outbox_router,
    };
    let native: Box<dyn RelayPoolServiceOptions> = Box::new(Adapter);
    let mut options = RelayPoolOutboxRouterOptions::new(
        native,
        |_| Ok(Default::default()),
        vec!["wss://relay.example".into()],
    );
    options.verify_event = Arc::new(|event| event["id"] == "a");
    options.get_signer_pubkey = Some(Box::new(|| Ok("author".into())));
    options.sign_event = Some(Box::new(|_| Ok(json!({"pubkey":"author","id":"a"}))));
    let mut router = create_relay_pool_outbox_router(options);
    let query = router
        .query(&[json!({"kinds":[1]})], &Default::default())
        .unwrap();
    assert_eq!(query.events[0]["event"], event("a"));
    let plan = router.plan_publish(&Default::default()).unwrap();
    let result = router
        .publish_with_plan(&json!({"kind":1}), &plan, &Default::default())
        .unwrap();
    assert!(result.ok);
    assert!(result.relays["wss://relay.example"]);
}

fn execute(service: &mut dyn ServiceHandler, m: &Value, signal: &ApprovalSignal) -> Vec<Value> {
    let service = service
        .relay_planner()
        .expect("paired relay planning and execution");
    let plan = service.plan_relay_operation("w", m).unwrap();
    let mut replies = Vec::new();
    service.execute_relay_operation("w", m, &plan, signal, &mut |m| replies.push(m));
    replies
}

#[test]
fn cancelled_replacement_never_closes_a_live_reader_or_touches_the_cache() {
    let host = Host::default();
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    let m = subscribe("s");
    handle(&mut service, "w", m.clone());
    let signal = ApprovalSignal::default();
    signal.cancel();
    assert!(execute(&mut service, &m, &signal).is_empty());
    assert!(
        execute(
            &mut service,
            &json!({"type":"relay.publish","event":event("e")}),
            &signal
        )
        .is_empty()
    );
    assert!(host.emit(0, RelayDelivery::Eose));
    assert_eq!(
        drain(&mut service),
        [("w".into(), json!({"type":"relay.eose","subId":"s"}))]
    );
    let state = host.0.lock().unwrap();
    assert_eq!(state.reads, 1);
    assert_eq!(state.subscriptions.len(), 1);
    assert!(state.cancelled.is_empty());
    assert!(state.publishes.is_empty());
}

#[test]
fn cancelling_a_cache_replay_stops_further_events_and_transport_start() {
    let host = Host::default();
    host.0.lock().unwrap().cached = vec![event("one"), event("two")];
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    let m = subscribe("s");
    let plan = service.plan_relay_operation("w", &m).unwrap();
    let signal = ApprovalSignal::default();
    let mut replies = Vec::new();
    service.execute_relay_operation("w", &m, &plan, &signal, &mut |m| {
        replies.push(m);
        signal.cancel();
    });
    assert_eq!(
        replies,
        [json!({"type":"relay.event","subId":"s","result":{"event":event("one")}})]
    );
    assert!(host.0.lock().unwrap().subscriptions.is_empty());
}

#[test]
fn cancellation_during_availability_check_prevents_network_calls() {
    let host = Host::default();
    let mut service = create_relay_pool_service(host.clone());
    for m in [
        subscribe("s"),
        json!({"type":"relay.publish","event":event("e")}),
    ] {
        let signal = ApprovalSignal::default();
        host.0.lock().unwrap().cancel_on_availability = Some(signal.clone());
        assert!(execute(&mut service, &m, &signal).is_empty());
        assert!(signal.aborted());
    }
    let state = host.0.lock().unwrap();
    assert!(state.subscriptions.is_empty());
    assert!(state.publishes.is_empty());
}

#[test]
fn cancelled_publish_suppresses_cache_and_result_after_transport_returns() {
    let host = Host::default();
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    let m = json!({"type":"relay.publishEncrypted","id":"p","event":event("ciphertext")});
    for failure in [None, Some("offline".to_owned())] {
        let signal = ApprovalSignal::default();
        host.0.lock().unwrap().cancel_on_publish = Some(signal.clone());
        host.0.lock().unwrap().publish_failure = failure;
        assert!(execute(&mut service, &m, &signal).is_empty());
        assert!(signal.aborted());
    }
    assert!(host.0.lock().unwrap().cached.is_empty());
    let signal = ApprovalSignal::default();
    host.0.lock().unwrap().publish_failure = None;
    host.0.lock().unwrap().cancel_on_store = Some(signal.clone());
    assert!(execute(&mut service, &m, &signal).is_empty());
    let state = host.0.lock().unwrap();
    assert_eq!(state.publishes.len(), 3);
    assert_eq!(state.cached, [event("ciphertext")]);
}

#[test]
fn cancellation_shuts_off_callbacks_and_discards_queued_items_before_drain() {
    let host = Host::default();
    let mut service =
        create_coordinated_relay(CoordinatedRelayOptions::new(host.clone(), host.clone()));
    let signal = ApprovalSignal::default();
    assert!(execute(&mut service, &subscribe("s"), &signal).is_empty());
    assert!(host.emit(0, RelayDelivery::event(event("stale"))));
    signal.cancel();
    assert!(!host.emit(0, RelayDelivery::Eose));
    assert!(drain(&mut service).is_empty());
    assert!(host.0.lock().unwrap().cached.is_empty());
    let fresh = ApprovalSignal::default();
    assert!(execute(&mut service, &subscribe("s"), &fresh).is_empty());
    assert!(!host.emit(0, RelayDelivery::event(event("late"))));
    assert!(host.emit(1, RelayDelivery::event(event("fresh"))));
    assert!(host.emit(1, RelayDelivery::Eose));
    host.0.lock().unwrap().cancel_on_store = Some(fresh.clone());
    assert!(drain(&mut service).is_empty());
    assert!(fresh.aborted());
    assert!(drain(&mut service).is_empty());
    let state = host.0.lock().unwrap();
    assert_eq!(state.cached, [event("fresh")]);
    assert_eq!(state.cancelled, [0, 1]);
}

#[test]
fn explicit_execution_closes_only_the_requested_reader_while_signal_is_active() {
    let host = Host::default();
    let mut service = create_relay_pool_service(host.clone());
    let m = subscribe("s");
    handle(&mut service, "other", m.clone());
    handle(&mut service, "w", m.clone());
    let plan = service.plan_relay_operation("w", &m).unwrap();
    let close = json!({"type":"relay.close","id":"c","subId":"s"});
    let cancelled = ApprovalSignal::default();
    cancelled.cancel();
    let mut replies = Vec::new();
    service.execute_relay_operation("w", &close, &plan, &cancelled, &mut |m| replies.push(m));
    assert!(host.emit(1, RelayDelivery::Eose));
    service.execute_relay_operation("w", &close, &plan, &ApprovalSignal::default(), &mut |m| {
        replies.push(m)
    });
    assert!(replies.is_empty());
    assert!(!host.emit(1, RelayDelivery::Eose));
    assert!(host.emit(0, RelayDelivery::Eose));
    assert_eq!(
        drain(&mut service),
        [("other".into(), json!({"type":"relay.eose","subId":"s"}))]
    );
    assert_eq!(host.0.lock().unwrap().cancelled, [1]);
}
