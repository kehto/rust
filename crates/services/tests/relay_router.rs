//! Outbox routing against NAP-OUTBOX #32 at 8865f73. The signed fixture also
//! runs through @kehto/services in relay_web.mjs.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use kehto_runtime::{ApprovalSignal, RelaySubscriptionHandle};
use kehto_services::{
    OutboxDirection, OutboxEventOptions, OutboxPublishOptions, OutboxQueryOptions,
    OutboxRelayOrigin, OutboxRelayPlan, OutboxRelayPool, OutboxRelaySource, OutboxRouter,
    OutboxSubscriptionSink, OutboxTarget, RelayCallback, RelayDelivery, RelayListEntry,
    RelayPoolOutboxRouterOptions, create_relay_pool_outbox_router,
};
use serde_json::{Value, json};

const OWN: &str = "wss://notes.example";
const INBOX: &str = "wss://inbox.example";
const HINT: &str = "wss://hint.example/path";
const FALLBACK: &str = "wss://fallback.example";
const OFFLINE: &str = "wss://offline.example";
const PRIVATE: &str = "ws://localhost";

fn signed() -> Value {
    serde_json::from_str::<Value>(include_str!("relay_web.json")).unwrap()["event"].clone()
}

#[derive(Default)]
struct Calls {
    offline: bool,
    initial: Vec<RelayDelivery>,
    opened: Vec<(String, OutboxRelayOrigin, Vec<String>)>,
    callbacks: Vec<RelayCallback>,
    closed: usize,
    published: Vec<(Value, Vec<String>)>,
    statuses: Option<Result<BTreeMap<String, bool>, String>>,
}

#[derive(Clone, Default)]
struct Pool(Arc<Mutex<Calls>>);
impl Pool {
    fn emit(&self, index: usize, item: RelayDelivery) -> bool {
        (self.0.lock().unwrap().callbacks[index])(item)
    }
    fn options(&self) -> RelayPoolOutboxRouterOptions {
        let mut options = RelayPoolOutboxRouterOptions::new(
            self.clone(),
            |_| {
                let entries = [
                    ("author", vec![INBOX.into()], vec![OWN.into()]),
                    ("friend", vec![INBOX.into(), OWN.into()], vec![HINT.into()]),
                    ("blocked", vec![PRIVATE.into()], vec![PRIVATE.into()]),
                    ("empty", vec![], vec![]),
                ];
                Ok(entries
                    .into_iter()
                    .map(|(key, read, write)| (key.into(), RelayListEntry { read, write }))
                    .collect())
            },
            vec![FALLBACK.into()],
        );
        options.get_signer_pubkey = Some(Box::new(|| Ok("author".into())));
        options.sign_event = Some(Box::new(|_| Ok(json!({"pubkey":"author","id":"signed"}))));
        options
    }

    fn publishing_options(&self) -> RelayPoolOutboxRouterOptions {
        let mut options = self.options();
        // Keep the synthetic signing identity isolated from NIP-01 verification tests.
        options.verify_event = Arc::new(|event| event["id"] == "signed");
        options
    }
}

impl OutboxRelayPool for Pool {
    fn subscribe(
        &mut self,
        _: &[Value],
        urls: &[String],
        callback: RelayCallback,
        origin: OutboxRelayOrigin,
        authors: &[String],
    ) -> Result<RelaySubscriptionHandle, String> {
        assert_eq!(urls.len(), 1);
        let mut calls = self.0.lock().unwrap();
        calls
            .opened
            .push((urls[0].clone(), origin, authors.to_owned()));
        if urls[0] == OFFLINE {
            callback(RelayDelivery::event(signed()));
            return Err("unavailable".into());
        }
        for item in &calls.initial {
            callback(item.clone());
        }
        calls.callbacks.push(callback);
        let calls = self.0.clone();
        Ok(RelaySubscriptionHandle::new(move || {
            calls.lock().unwrap().closed += 1
        }))
    }

    fn publish(
        &mut self,
        event: &Value,
        urls: &[String],
    ) -> Result<Option<BTreeMap<String, bool>>, String> {
        let mut calls = self.0.lock().unwrap();
        calls.published.push((event.clone(), urls.to_vec()));
        calls.statuses.clone().transpose()
    }

    fn is_available(&self) -> bool {
        !self.0.lock().unwrap().offline
    }
}

#[derive(Default)]
struct Sink(Vec<Value>, Vec<String>);
impl OutboxSubscriptionSink for Sink {
    fn event(&mut self, event: Value) {
        self.0.push(event);
    }
    fn closed(&mut self, why: Option<&str>) {
        self.1.push(why.unwrap_or_default().into());
    }
}

fn plan(urls: &[&str]) -> OutboxRelayPlan {
    OutboxRelayPlan {
        relays: urls.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn discovery_uses_write_for_read_and_inbox_for_write_and_preserves_owners() {
    let pool = Pool::default();
    let mut router = create_relay_pool_outbox_router(pool.options());
    let read = router
        .plan_read(
            &[json!({"authors":["author","author","friend"]})],
            &OutboxQueryOptions {
                authors: vec!["missing".into()],
                relays: vec![PRIVATE.into(), "http://bad.example".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(read.relays, [OWN, HINT]);
    assert_eq!(read.source, OutboxRelaySource::Nip65);
    assert_eq!(read.missing_authors, ["missing"]);
    assert_eq!(
        read.routing[OWN],
        (OutboxRelayOrigin::Nip65, vec!["author".into()])
    );
    assert_eq!(read.routing[HINT].1, ["friend"]);
    let target = OutboxTarget {
        authors: vec!["friend".into(), "author".into()],
        direction: OutboxDirection::Write,
        ..Default::default()
    };
    assert_eq!(router.resolve_relays(&target).unwrap().relays, [INBOX, OWN]);
    let target = OutboxTarget {
        pubkey: Some("empty".into()),
        ..Default::default()
    };
    assert_eq!(router.resolve_relays(&target).unwrap().relays, [FALLBACK]);
    assert!(pool.0.lock().unwrap().opened.is_empty());
    let mut options = pool.options();
    options.load_relay_lists = Box::new(|_| Err("discovery error".into()));
    options.is_relay_allowed = Some(Box::new(|_| true));
    options.fallback_relays.clear();
    let mut router = create_relay_pool_outbox_router(options);
    let read = router.resolve_relays(&target).unwrap();
    assert_eq!(read.source, OutboxRelaySource::Fallback);
    assert!(read.relays.is_empty());
    let read = router
        .plan_read(
            &[],
            &OutboxQueryOptions {
                relays: vec![PRIVATE.into(), "ws://u:p@localhost".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(read.source, OutboxRelaySource::Policy);
    assert_eq!(read.relays, [PRIVATE]);
}

#[test]
fn validates_signatures_and_filters_before_admission_and_merges_only_observed_relays() {
    let pool = Pool::default();
    let event = signed();
    let mut forged = event.clone();
    forged["content"] = json!("tampered");
    let mut router = create_relay_pool_outbox_router(pool.options());
    let filters = [json!({"kinds":[1]})];
    let mut stream = router
        .query_with_plan(
            &filters,
            &Default::default(),
            &plan(&[OWN, INBOX, HINT]),
            ApprovalSignal::default(),
        )
        .unwrap();
    assert!(pool.emit(0, RelayDelivery::event(forged)));
    assert!(pool.emit(0, RelayDelivery::Eose));
    assert!(pool.emit(
        1,
        RelayDelivery::Event {
            event: event.clone(),
            observed_relay_urls: Some(vec![PRIVATE.into()])
        }
    ));
    assert!(pool.emit(1, RelayDelivery::event(event.clone())));
    let mut arrivals = vec![];
    assert!(stream.poll(&mut |v| arrivals.push(v)).is_none());
    assert_eq!(arrivals.len(), 1);
    assert_eq!(arrivals[0]["event"], event);
    assert_eq!(arrivals[0]["sidecar"]["relayHints"], json!([INBOX]));
    pool.emit(1, RelayDelivery::Eose);
    pool.emit(2, RelayDelivery::event(event.clone()));
    pool.emit(2, RelayDelivery::Eose);
    let result = stream.poll(&mut |_| panic!("duplicate")).unwrap();
    assert_eq!(result.events.len(), 1);
    assert_eq!(
        result.events[0]["sidecar"]["relayHints"],
        json!([INBOX, HINT])
    );
    assert!(!result.incomplete);
    assert_eq!(result, stream.close());
    assert!(!pool.emit(1, RelayDelivery::Eose));
    assert_eq!(pool.0.lock().unwrap().closed, 3);
}

#[test]
fn streamed_arrivals_precede_the_newest_first_aggregate_limit() {
    let pool = Pool::default();
    let mut options = pool.options();
    options.verify_event = Arc::new(|_| true);
    let mut router = create_relay_pool_outbox_router(options);
    let read = OutboxQueryOptions {
        limit: Some(1),
        ..Default::default()
    };
    let mut stream = router.query_stream(&[json!({"kinds":[1]})], &read).unwrap();
    for (id, kind, ts) in [("older", 1, 1), ("newer", 1, 2), ("wrong kind", 2, 3)] {
        pool.emit(
            0,
            RelayDelivery::event(json!({"id":id,"kind":kind,"created_at":ts})),
        );
    }
    pool.emit(0, RelayDelivery::Eose);
    let mut ids = vec![];
    let result = stream
        .poll(&mut |v| ids.push(v["event"]["id"].clone()))
        .unwrap();
    assert_eq!(ids, ["older", "newer"]);
    assert_eq!(result.events.len(), 1);
    assert_eq!(result.events[0]["event"]["id"], "newer");
}

#[test]
fn eose_waits_for_all_attached_relays_and_network_failures_stay_partial() {
    let pool = Pool::default();
    let mut router = create_relay_pool_outbox_router(pool.options());
    let mut query = router
        .query_with_plan(
            &[],
            &Default::default(),
            &plan(&[OFFLINE, OWN, PRIVATE, OWN, HINT]),
            ApprovalSignal::default(),
        )
        .unwrap();
    pool.emit(0, RelayDelivery::Eose);
    assert!(query.poll(&mut |_| panic!("failed attachment")).is_none());
    pool.emit(1, RelayDelivery::Closed(Some("offline".into())));
    let result = query.poll(&mut |_| panic!()).unwrap();
    assert!(result.incomplete);
    assert!(result.error.is_none());
    let mut query = router.query_stream(&[], &Default::default()).unwrap();
    pool.emit(2, RelayDelivery::event(signed()));
    assert!(query.poll(&mut |_| {}).is_none());
    let partial = query.close();
    assert!(partial.incomplete);
    assert_eq!(partial.events.len(), 1);
    let read = OutboxQueryOptions {
        timeout_ms: Some(0),
        ..Default::default()
    };
    assert_eq!(
        router.query(&[], &read).unwrap().error.as_deref(),
        Some("relay timeout")
    );
    pool.0.lock().unwrap().offline = true;
    let result = router.query(&[], &read).unwrap();
    assert_eq!(result.error.as_deref(), Some("relay list unavailable"));
}

#[test]
fn event_lookup_enforces_the_requested_id_and_author() {
    let pool = Pool::default();
    let event = signed();
    pool.0.lock().unwrap().initial = vec![RelayDelivery::event(event.clone()), RelayDelivery::Eose];
    let mut router = create_relay_pool_outbox_router(pool.options());
    let options = OutboxEventOptions {
        author: Some(event["pubkey"].as_str().unwrap().into()),
        ..Default::default()
    };
    let hit = router
        .get_event(event["id"].as_str().unwrap(), &options)
        .unwrap();
    assert_eq!(hit.result.unwrap()["event"], event);
    assert!(hit.incomplete);
    let missing = router.get_event("unknown", &Default::default()).unwrap();
    assert_eq!(missing.error.as_deref(), Some("not found"));
    assert!(router.get_event("", &options).is_err());
}

#[test]
fn cancellation_and_live_close_stop_callbacks_even_after_id_reuse() {
    let pool = Pool::default();
    let mut options = pool.options();
    options.verify_event = Arc::new(|_| true);
    let mut router = create_relay_pool_outbox_router(options);
    let signal = ApprovalSignal::default();
    let read = OutboxQueryOptions {
        limit: Some(1),
        ..Default::default()
    };
    let mut live = router
        .subscribe_with_plan(&[], &read, &plan(&[OWN]), signal.clone())
        .unwrap();
    for id in ["one", "one", "two"] {
        pool.emit(0, RelayDelivery::event(json!({"id":id})));
    }
    pool.emit(0, RelayDelivery::Eose);
    pool.emit(0, RelayDelivery::event(json!({"id":"three"})));
    let mut sink = Sink::default();
    live.poll(&mut sink);
    assert_eq!(sink.0.len(), 2);
    assert_eq!(sink.0[1]["event"]["id"], "three");
    pool.emit(0, RelayDelivery::event(json!({"id":"late"})));
    signal.cancel();
    live.poll(&mut sink);
    live.poll(&mut sink);
    live.close();
    assert_eq!(sink.0.len(), 2);
    assert_eq!(sink.1, ["policy denied"]);
    assert!(!pool.emit(0, RelayDelivery::Eose));
    let mut query = router
        .query_with_plan(&[], &read, &plan(&[OWN]), signal)
        .unwrap();
    let result = query.poll(&mut |_| panic!()).unwrap();
    assert_eq!(result.error.as_deref(), Some("policy denied"));
    assert!(!result.incomplete);
    let mut new = router.subscribe(&[], &read).unwrap();
    for _ in 0..1024 {
        assert!(pool.emit(1, RelayDelivery::Eose));
    }
    assert!(!pool.emit(1, RelayDelivery::Eose));
    new.poll(&mut sink);
    assert_eq!(sink.1[1], "relay queue full");
    pool.0.lock().unwrap().offline = true;
    router.subscribe(&[], &read).unwrap().poll(&mut sink);
    assert_eq!(sink.1[2], "relay list unavailable");
}

#[test]
fn plans_required_outbox_and_inboxes_then_signs_once_for_the_deduplicated_union() {
    let pool = Pool::default();
    let mut options = pool.publishing_options();
    let signed_once = Arc::new(Mutex::new(0));
    let observed = signed_once.clone();
    options.sign_event = Some(Box::new(move |_| {
        *observed.lock().unwrap() += 1;
        Ok(json!({"pubkey":"author","id":"signed"}))
    }));
    let mut router = create_relay_pool_outbox_router(options);
    let fanout = OutboxPublishOptions {
        to_inboxes: vec!["friend".into(), "friend".into()],
        relays: vec![PRIVATE.into(), HINT.into(), OWN.into()],
        ..Default::default()
    };
    let targets = router.plan_publish(&fanout).unwrap();
    assert_eq!(targets.required_relays, [OWN, INBOX]);
    assert_eq!(targets.relays, [OWN, INBOX, HINT]);
    assert_eq!(*signed_once.lock().unwrap(), 0);
    pool.0.lock().unwrap().statuses = Some(Ok(BTreeMap::from([
        (OWN.into(), true),
        (HINT.into(), true),
    ])));
    let denied = router
        .publish_with_plan(&json!({}), &targets, &ApprovalSignal::default())
        .unwrap();
    assert_eq!(denied.error.as_deref(), Some("relay timeout"));
    assert!(!denied.relays[INBOX]);
    assert_eq!(*signed_once.lock().unwrap(), 1);
    assert_eq!(pool.0.lock().unwrap().published[0].1, targets.relays);
    pool.0.lock().unwrap().statuses = None;
    let sent = router.publish(&json!({}), &fanout).unwrap();
    assert!(sent.ok);
    assert_eq!(sent.event_id.as_deref(), Some("signed"));
    assert_eq!(*signed_once.lock().unwrap(), 2);
    let mut hints_only = OutboxPublishOptions {
        to_outbox: false,
        ..Default::default()
    };
    assert_eq!(
        router
            .publish(&json!({}), &hints_only)
            .unwrap()
            .error
            .as_deref(),
        Some("relay list unavailable")
    );
    hints_only.relays = vec![HINT.into()];
    assert!(router.publish(&json!({}), &hints_only).unwrap().ok);
}

#[test]
fn own_fallback_is_not_an_inbox_and_no_unapproved_url_is_added_after_signing() {
    let pool = Pool::default();
    let mut options = pool.publishing_options();
    options.get_signer_pubkey = Some(Box::new(|| Ok("absent".into())));
    let mut router = create_relay_pool_outbox_router(options);
    let fallback = router.plan_publish(&Default::default()).unwrap();
    assert_eq!(fallback.required_relays, [FALLBACK]);
    let changed = router
        .publish_with_plan(&json!({}), &fallback, &ApprovalSignal::default())
        .unwrap();
    assert_eq!(changed.error.as_deref(), Some("signing identity changed"));
    for (key, why) in [
        ("blocked", "policy denied"),
        ("absent", "relay list unavailable"),
        ("empty", "relay list unavailable"),
    ] {
        assert_eq!(
            router
                .plan_publish(&OutboxPublishOptions {
                    to_inboxes: vec![key.into()],
                    ..Default::default()
                })
                .unwrap_err(),
            why
        );
    }
    let mut options = pool.publishing_options();
    options.get_signer_pubkey = Some(Box::new(|| Ok("absent".into())));
    options.sign_event = Some(Box::new(|_| Ok(json!({"pubkey":"absent","id":"signed"}))));
    options.fallback_relays.clear();
    let mut router = create_relay_pool_outbox_router(options);
    assert_eq!(
        router.plan_publish(&Default::default()).unwrap_err(),
        "relay list unavailable"
    );
    assert_eq!(
        router
            .publish(&json!({}), &Default::default())
            .unwrap()
            .error
            .as_deref(),
        Some("relay list unavailable")
    );
    assert!(pool.0.lock().unwrap().published.is_empty());
}

#[test]
fn publish_checks_authorization_before_and_after_signing_and_classifies_refusals() {
    let pool = Pool::default();
    let mut options = pool.publishing_options();
    let signal = ApprovalSignal::default();
    let abort = signal.clone();
    options.sign_event = Some(Box::new(move |_| {
        abort.cancel();
        Ok(json!({"pubkey":"author","id":"signed"}))
    }));
    let mut router = create_relay_pool_outbox_router(options);
    for _ in 0..2 {
        let reply = router
            .publish_with_plan(&json!({}), &plan(&[OWN]), &signal)
            .unwrap();
        assert_eq!(reply.error.as_deref(), Some("policy denied"));
    }
    let mut options = pool.publishing_options();
    options.sign_event = Some(Box::new(|_| Ok(json!({}))));
    let mut router = create_relay_pool_outbox_router(options);
    let mut invalid = plan(&[OWN]);
    invalid.required_relays.push(INBOX.into());
    for (target, why) in [
        (plan(&[]), "relay list unavailable"),
        (plan(&[PRIVATE]), "policy denied"),
        (invalid, "policy denied"),
        (plan(&[OWN]), "publish denied"),
    ] {
        let reply = router
            .publish_with_plan(&json!({}), &target, &ApprovalSignal::default())
            .unwrap();
        assert_eq!(reply.error.as_deref(), Some(why));
    }
    assert_eq!(
        router
            .publish(&json!({}), &Default::default())
            .unwrap()
            .error
            .as_deref(),
        Some("publish denied")
    );
    assert!(pool.0.lock().unwrap().published.is_empty());
    let mut router = create_relay_pool_outbox_router(pool.publishing_options());
    for (err, why) in [
        ("publish denied", "publish denied"),
        ("relay list unavailable", "relay list unavailable"),
        ("socket", "relay timeout"),
    ] {
        pool.0.lock().unwrap().statuses = Some(Err(err.into()));
        assert_eq!(
            router
                .publish(&json!({}), &Default::default())
                .unwrap()
                .error
                .as_deref(),
            Some(why)
        );
    }
    pool.0.lock().unwrap().offline = true;
    assert_eq!(
        router
            .publish(&json!({}), &Default::default())
            .unwrap()
            .error
            .as_deref(),
        Some("relay list unavailable")
    );
}

#[test]
fn outbox_refuses_a_tampered_signature_before_contacting_the_transport() {
    let pool = Pool::default();
    let mut options = pool.options();
    let mut forged = signed();
    forged["content"] = json!("changed after signing");
    options.sign_event = Some(Box::new(move |_| Ok(forged.clone())));
    let mut router = create_relay_pool_outbox_router(options);
    let response = router
        .publish_with_plan(&json!({}), &plan(&[OWN]), &ApprovalSignal::default())
        .unwrap();
    assert_eq!(response.error.as_deref(), Some("publish denied"));
    assert!(response.event.is_none());
    assert!(pool.0.lock().unwrap().published.is_empty());
}
