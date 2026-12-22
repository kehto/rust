//! Deferred NIP-65 metadata must never expand an already approved plan.
//! These cases mirror the web router's synchronous and asynchronous discovery tests.

use kehto_runtime::{
    PermissionAdapter, PermissionCategory, PermissionRuleAction, RelaySubscriptionHandle, Runtime,
    RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use kehto_services::{
    OutboxQueryOptions, OutboxRelayOrigin, OutboxRelayPool, OutboxRouter, OutboxServiceOptions,
    OutboxSubscriptionSink, RelayCallback, RelayDelivery, RelayListEntry, RelayPoolOutboxRouter,
    RelayPoolOutboxRouterOptions, create_outbox_service, create_relay_pool_outbox_router,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, mpsc},
};

const FALLBACK: &str = "wss://fallback.example";
const HINT: &str = "wss://hint.example";
const NOTES: &str = "wss://notes.example";
const AUTHOR: &str = "alice";

type Lists = BTreeMap<String, RelayListEntry>;
type SendLists = kehto_services::RelayListReply;
type Lookup = mpsc::Receiver<(Vec<String>, SendLists)>;

fn lists() -> Lists {
    [
        (
            AUTHOR.into(),
            RelayListEntry {
                read: vec![],
                write: vec![NOTES.into(), NOTES.into()],
            },
        ),
        (
            "unrequested".into(),
            RelayListEntry {
                read: vec![],
                write: vec![HINT.into()],
            },
        ),
    ]
    .into()
}

struct Link {
    source: String,
    origin: OutboxRelayOrigin,
    authors: Vec<String>,
    callback: RelayCallback,
}

#[derive(Clone, Default)]
struct Pool(Arc<Mutex<Vec<Link>>>);

impl Pool {
    fn emit(&self, index: usize, item: RelayDelivery) -> bool {
        (self.0.lock().unwrap()[index].callback)(item)
    }
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    fn assert_link(&self, index: usize, url: &str, origin: OutboxRelayOrigin, authors: &[&str]) {
        let links = self.0.lock().unwrap();
        assert_eq!(links[index].source, url);
        assert_eq!(links[index].origin, origin);
        assert_eq!(links[index].authors, authors);
    }
    fn build(&self, delayed: bool) -> (RelayPoolOutboxRouter, Lookup) {
        let mut options =
            RelayPoolOutboxRouterOptions::new(self.clone(), |_| Ok(lists()), vec![FALLBACK.into()]);
        options.verify_event = Arc::new(|_| true);
        let (sender, receiver) = mpsc::channel();
        if delayed {
            options.load_relay_lists_async = Some(Arc::new(move |authors, tx| {
                sender.send((authors.to_owned(), tx)).unwrap();
            }));
        }
        (create_relay_pool_outbox_router(options), receiver)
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
        self.0.lock().unwrap().push(Link {
            source: urls[0].clone(),
            origin,
            authors: authors.to_owned(),
            callback,
        });
        Ok(RelaySubscriptionHandle::new(|| {}))
    }
    fn publish(
        &mut self,
        _: &Value,
        _: &[String],
    ) -> Result<Option<BTreeMap<String, bool>>, String> {
        panic!("read-only test")
    }
    fn is_available(&self) -> bool {
        true
    }
}

fn options() -> OutboxQueryOptions {
    OutboxQueryOptions {
        authors: vec![AUTHOR.into(), AUTHOR.into()],
        ..Default::default()
    }
}

#[derive(Default)]
struct Live(Vec<Value>);
impl OutboxSubscriptionSink for Live {
    fn event(&mut self, value: Value) {
        self.0.push(value);
    }
    fn closed(&mut self, _: Option<&str>) {
        panic!("live read should stay open")
    }
}

#[test]
fn direct_hints_are_immediate_and_retain_their_origin_if_also_discovered() {
    use OutboxRelayOrigin::*;
    let pool = Pool::default();
    let (mut router, _) = pool.build(false);
    let read = OutboxQueryOptions {
        relays: vec![HINT.into(), "ws://localhost".into()],
        ..Default::default()
    };
    let _query = router.query_stream(&[], &read).unwrap();
    pool.assert_link(0, HINT, Hint, &[]);
    pool.assert_link(1, FALLBACK, Fallback, &[]);
    let _live = router.subscribe(&[], &read).unwrap();
    pool.assert_link(2, HINT, Hint, &[]);
    assert_eq!(pool.len(), 3);
    let read = OutboxQueryOptions {
        relays: vec![NOTES.into()],
        ..options()
    };
    let _query = router.query_stream(&[], &read).unwrap();
    pool.assert_link(3, NOTES, Hint, &[AUTHOR]);
    assert_eq!(pool.len(), 4);
}

#[test]
fn seed_eose_waits_for_discovery_and_merges_observations_without_restreaming() {
    use OutboxRelayOrigin::*;
    let pool = Pool::default();
    let (mut router, lookups) = pool.build(true);
    let mut query = router
        .query_stream(&[json!({"kinds":[1]})], &options())
        .unwrap();
    let (keys, resolve) = lookups.try_recv().unwrap();
    assert_eq!(keys, [AUTHOR]);
    pool.assert_link(0, FALLBACK, Fallback, &[AUTHOR]);
    let event = json!({"id":"note","kind":1});
    pool.emit(0, RelayDelivery::event(event.clone()));
    pool.emit(0, RelayDelivery::Eose);
    let mut seen = vec![];
    assert!(query.poll(&mut |v| seen.push(v)).is_none());
    assert_eq!(seen.len(), 1);
    resolve.send(Ok(lists())).unwrap();
    assert!(query.poll(&mut |_| panic!()).is_none());
    pool.assert_link(1, NOTES, Nip65, &[AUTHOR]);
    assert_eq!(pool.len(), 2);
    pool.emit(1, RelayDelivery::event(event));
    pool.emit(1, RelayDelivery::Eose);
    let result = query.poll(&mut |_| panic!("duplicate arrival")).unwrap();
    assert!(!result.incomplete);
    assert_eq!(
        result.events[0]["sidecar"]["relayHints"],
        json!([FALLBACK, NOTES])
    );
    assert!(!pool.emit(1, RelayDelivery::Eose));
}

#[test]
fn closing_or_expiring_an_unresolved_read_never_opens_late_relays() {
    let pool = Pool::default();
    let (mut router, lookups) = pool.build(true);
    let mut query = router.query_stream(&[], &options()).unwrap();
    let (_, resolve) = lookups.try_recv().unwrap();
    assert!(query.close().incomplete);
    assert!(resolve.send(Ok(lists())).is_err());
    let mut live = router.subscribe(&[], &options()).unwrap();
    let (_, resolve) = lookups.try_recv().unwrap();
    live.close();
    assert!(resolve.send(Ok(lists())).is_err());
    let read = OutboxQueryOptions {
        timeout_ms: Some(0),
        ..options()
    };
    let mut expired = router.query_stream(&[], &read).unwrap();
    let (_, resolve) = lookups.try_recv().unwrap();
    resolve.send(Ok(lists())).unwrap();
    assert!(expired.poll(&mut |_| panic!()).unwrap().incomplete);
    assert_eq!(pool.len(), 3);
}

#[test]
fn missing_metadata_keeps_live_seed_and_marks_bounded_read_incomplete() {
    let pool = Pool::default();
    let (mut router, lookups) = pool.build(true);
    let mut live = router.subscribe(&[], &options()).unwrap();
    let (_, resolve) = lookups.try_recv().unwrap();
    resolve.send(Err("index not available".into())).unwrap();
    pool.emit(0, RelayDelivery::event(json!({"id":"note"})));
    let mut sink = Live::default();
    live.poll(&mut sink);
    assert_eq!(sink.0.len(), 1);
    let mut query = router.query_stream(&[], &options()).unwrap();
    drop(lookups.try_recv().unwrap());
    pool.emit(1, RelayDelivery::Eose);
    let result = query.poll(&mut |_| panic!()).unwrap();
    assert!(result.incomplete);
    assert!(result.error.is_none());
}

fn scoped(pool: &Pool, network: PermissionRuleAction) -> (Runtime, Lookup) {
    let (router, lookups) = pool.build(true);
    let permissions = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(move |_, requirements| {
            if requirements
                .iter()
                .any(|r| r.category == PermissionCategory::Network)
            {
                network
            } else {
                PermissionRuleAction::Allow
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    runtime.register_service(
        "outbox",
        create_outbox_service(OutboxServiceOptions::new(router)),
    );
    runtime.register_session(session());
    (runtime, lookups)
}

fn session() -> SessionEntry {
    SessionEntry::new("feed", "reader", "a".repeat(64))
        .with_domains(["outbox"])
        .with_manifest_key(format!("nip5d:35129:{}:reader", "b".repeat(64)))
}

fn request(kind: &str) -> Value {
    json!({"type":kind,"id":"one","subId":"news","filters":{"kinds":[1]},"options":{"authors":[AUTHOR]}})
}

#[test]
fn scoped_reads_wait_for_discovery_then_approve_only_the_final_origin() {
    let pool = Pool::default();
    let (mut runtime, lookups) = scoped(&pool, PermissionRuleAction::Allow);
    let query = request("outbox.query");
    assert!(runtime.handle_message("feed", &query).is_empty());
    let (_, resolve) = lookups.try_recv().unwrap();
    assert_eq!(pool.len(), 0);
    resolve.send(Ok(lists())).unwrap();
    assert!(runtime.poll().is_empty());
    pool.assert_link(0, NOTES, OutboxRelayOrigin::Nip65, &[AUTHOR]);
    assert_eq!(pool.len(), 1);
    pool.emit(0, RelayDelivery::Eose);
    let result = runtime.poll();
    assert_eq!(
        result[0].message,
        json!({"type":"outbox.query.result","id":"one","events":[]})
    );
    let (mut denied, lookups) = scoped(&pool, PermissionRuleAction::Deny);
    assert!(denied.handle_message("feed", &query).is_empty());
    lookups.try_recv().unwrap().1.send(Ok(lists())).unwrap();
    assert_eq!(denied.poll()[0].message["error"], "policy denied");
    assert_eq!(pool.len(), 1);
}

#[test]
fn close_replacement_and_service_retirement_cancel_pending_scoped_plans() {
    let pool = Pool::default();
    for retired in 0..5 {
        let (mut runtime, lookups) = scoped(&pool, PermissionRuleAction::Allow);
        let live = request("outbox.subscribe");
        assert!(runtime.handle_message("feed", &live).is_empty());
        let (_, resolve) = lookups.try_recv().unwrap();
        match retired {
            0 => {
                let close = json!({"type":"outbox.close","subId":"news"});
                assert_eq!(
                    runtime.handle_message("feed", &close)[0].message["type"],
                    "outbox.closed"
                );
            }
            1 => {
                runtime.handle_message("feed", &live);
            }
            2 => {
                runtime.register_session(session());
            }
            3 => {
                runtime.unregister_service("outbox");
            }
            _ => {
                assert!(runtime.revoke(&session().identity(), "outbox:write"));
                runtime.poll();
            }
        }
        assert!(resolve.send(Ok(lists())).is_err());
        assert_eq!(pool.len(), 0);
    }
}

#[test]
fn runtime_wakes_for_outbox_metadata_and_external_transport_events() {
    let pool = Pool::default();
    let (router, lookups) = pool.build(true);
    let (wake, woken) = mpsc::channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
        ..Default::default()
    });
    runtime.register_session(session());
    runtime.register_service(
        "outbox",
        create_outbox_service(OutboxServiceOptions::new(router)),
    );
    let request = request("outbox.subscribe");
    assert!(runtime.handle_message("feed", &request).is_empty());
    assert!(woken.try_recv().is_err());
    lookups.try_recv().unwrap().1.send(Ok(lists())).unwrap();
    assert!(woken.try_recv().is_ok());
    runtime.poll();
    assert_eq!(pool.len(), 2);
    let callback = pool.0.lock().unwrap().remove(1).callback;
    assert!(callback(RelayDelivery::event(
        json!({"id":"note","kind":1})
    )));
    assert!(woken.try_recv().is_ok());
    let delivered = runtime.poll();
    assert_eq!(delivered[0].message["type"], "outbox.event");
    assert_eq!(delivered[0].message["result"]["event"]["id"], "note");
}

#[test]
fn web_deferred_discovery_matches_routes_stream_and_final_signed_result() {
    let tape: Value = serde_json::from_str(include_str!("relay_web.json")).unwrap();
    let expected = &tape["discovery"];
    let event = &tape["event"];
    let key = event["pubkey"].as_str().unwrap().to_owned();
    let pool = Pool::default();
    let (queue, lookups) = mpsc::channel();
    let mut options = RelayPoolOutboxRouterOptions::new(
        pool.clone(),
        |_| Ok(Lists::new()),
        vec![FALLBACK.into()],
    );
    options.load_relay_lists_async = Some(Arc::new(move |_, reply| queue.send(reply).unwrap()));
    let mut router = create_relay_pool_outbox_router(options);
    let read = OutboxQueryOptions {
        authors: vec![key.clone()],
        ..Default::default()
    };
    let mut stream = router.query_stream(&[json!({"kinds":[1]})], &read).unwrap();
    pool.emit(0, RelayDelivery::event(event.clone()));
    pool.emit(0, RelayDelivery::Eose);
    let mut arrivals = vec![];
    assert!(stream.poll(&mut |v| arrivals.push(v)).is_none());
    let lists = RelayListEntry::from_nip65(&[
        kehto_nip::RelayEntry {
            url: "wss://inbox.example".into(),
            read: true,
            write: false,
        },
        kehto_nip::RelayEntry {
            url: NOTES.into(),
            read: false,
            write: true,
        },
    ]);
    lookups
        .try_recv()
        .unwrap()
        .send(Ok([(key, lists)].into()))
        .unwrap();
    assert!(stream.poll(&mut |v| arrivals.push(v)).is_none());
    pool.emit(1, RelayDelivery::event(event.clone()));
    pool.emit(1, RelayDelivery::Eose);
    let result = stream.poll(&mut |v| arrivals.push(v)).unwrap();
    let routes: Vec<_> = pool
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|link| {
            let origin = match link.origin {
                OutboxRelayOrigin::Fallback => "fallback",
                OutboxRelayOrigin::Hint => "hint",
                OutboxRelayOrigin::Nip65 => "nip65",
            };
            json!({"url":link.source,"origin":origin,"authors":link.authors})
        })
        .collect();
    assert_eq!(json!(routes), expected["routes"]);
    assert_eq!(json!(arrivals), expected["arrivals"]);
    assert_eq!(json!(result), expected["result"]);
}
