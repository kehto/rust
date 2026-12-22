//! NAP-OUTBOX #32 at 8865f73. Exercise real service lifecycle and transports.
//! Host-only reads remain available to hosts while scoped execution is adopted.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use kehto_runtime::{
    PermissionAdapter, PermissionRuleAction, RelaySubscriptionHandle, Runtime, RuntimeAdapter,
    RuntimePermissions, ServiceHandler, SessionEntry,
};
use kehto_services::{
    OutboxRelayOrigin, OutboxRelayPool, OutboxService, OutboxServiceOptions, RelayCallback,
    RelayDelivery, RelayPoolOutboxRouter, RelayPoolOutboxRouterOptions, create_outbox_service,
    create_relay_pool_outbox_router,
};
use serde_json::{Value, json};

fn event() -> Value {
    serde_json::from_str::<Value>(include_str!("relay_web.json")).unwrap()["event"].clone()
}

#[derive(Default)]
struct Log {
    callbacks: Vec<RelayCallback>,
    closed: usize,
    signed: usize,
}
#[derive(Clone, Default)]
struct Pool(Arc<Mutex<Log>>);

impl Pool {
    fn emit(&self, n: usize, item: RelayDelivery) -> bool {
        (self.0.lock().unwrap().callbacks[n])(item)
    }
    fn router(&self) -> RelayPoolOutboxRouter {
        let mut options = RelayPoolOutboxRouterOptions::new(
            self.clone(),
            |_| Ok(BTreeMap::new()),
            vec!["wss://fallback.example".into()],
        );
        let fixture = event();
        let key = fixture["pubkey"].as_str().unwrap().to_owned();
        options.get_signer_pubkey = Some(Box::new(move || Ok(key.clone())));
        let log = self.0.clone();
        options.sign_event = Some(Box::new(move |_| {
            log.lock().unwrap().signed += 1;
            Ok(fixture.clone())
        }));
        create_relay_pool_outbox_router(options)
    }
    fn service(&self) -> OutboxService {
        create_outbox_service(OutboxServiceOptions::new(self.router()))
    }
}

impl OutboxRelayPool for Pool {
    fn subscribe(
        &mut self,
        _: &[Value],
        _: &[String],
        callback: RelayCallback,
        _: OutboxRelayOrigin,
        _: &[String],
    ) -> Result<RelaySubscriptionHandle, String> {
        self.0.lock().unwrap().callbacks.push(callback);
        let log = self.0.clone();
        Ok(RelaySubscriptionHandle::new(move || {
            log.lock().unwrap().closed += 1
        }))
    }
    fn publish(
        &mut self,
        _: &Value,
        _: &[String],
    ) -> Result<Option<BTreeMap<String, bool>>, String> {
        Ok(None)
    }
    fn is_available(&self) -> bool {
        true
    }
}

fn send(service: &mut dyn ServiceHandler, window: &str, msg: &Value) -> Vec<Value> {
    let mut replies = vec![];
    service.handle_message(window, msg, &mut |v| replies.push(v));
    replies
}

fn drain(service: &mut dyn ServiceHandler) -> Vec<(String, Value)> {
    let mut replies = vec![];
    service.drain_messages(&mut |w, v| replies.push((w.into(), v)));
    replies
}

fn subscribe() -> Value {
    json!({"type":"outbox.subscribe","filters":[{"kinds":[1]}],"subId":"news"})
}

#[test]
fn rejects_malformed_payloads_and_legacy_hints_before_router_selection() {
    let pool = Pool::default();
    let mut service = pool
        .service()
        .with_warning_sink(|_| panic!("warning on rejected operation"));
    assert_eq!(service.descriptor().name, "outbox");
    for kind in [
        "outbox.subscribe",
        "outbox.close",
        "outbox.event",
        "outbox.unknown",
    ] {
        assert!(send(&mut service, "w", &json!({"type":kind})).is_empty());
    }
    for kind in [
        "outbox.resolveRelays",
        "outbox.publish",
        "outbox.getEvent",
        "outbox.query",
        "outbox.subscribe",
    ] {
        let msg = json!({"type":kind,"id":"q","subId":"s","filters":[null,"bad"]});
        let responses = send(&mut service, "w", &msg);
        assert_eq!(responses.len(), 1);
        let reply = &responses[0];
        let field = if kind == "outbox.subscribe" {
            "reason"
        } else {
            "error"
        };
        assert_eq!(reply[field], "invalid filter");
        if kind == "outbox.resolveRelays" {
            continue;
        }
        let msg = json!({"type":kind,"id":"q","subId":"s","filters":{},"event":{},"eventId":"e",
            "options":{"relays":["wss://hint.example"]}});
        let denied = &send(&mut service, "w", &msg)[0];
        assert_eq!(
            denied[field],
            "relay hints require RuntimeAdapter.permissions and planned OUTBOX execution"
        );
        match kind {
            "outbox.subscribe" => assert_eq!(denied["subId"], "s"),
            "outbox.query" => assert_eq!(denied["events"], json!([])),
            "outbox.publish" => assert_eq!(denied["ok"], false),
            _ => assert_eq!(denied["id"], "q"),
        }
    }
    assert!(pool.0.lock().unwrap().callbacks.is_empty());
    assert_eq!(pool.0.lock().unwrap().signed, 0);
}

#[test]
fn warns_once_for_actual_host_execution_and_resolves_using_host_only_policy() {
    let pool = Pool::default();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let record = warnings.clone();
    let mut service = pool
        .service()
        .with_warning_sink(move |text| record.lock().unwrap().push(text.to_owned()));
    let resolve = json!({"type":"outbox.resolveRelays","id":"plan","target":{"direction":"read","authors":[null,42,"chat"]}});
    let reply = &send(&mut service, "w", &resolve)[0];
    assert_eq!(
        reply["plan"],
        json!({"relays":["wss://fallback.example"],"source":"fallback","missingAuthors":["chat"]})
    );
    assert!(warnings.lock().unwrap().is_empty());
    let publish = json!({"type":"outbox.publish","id":"sign","event":{"content":"draft"}});
    assert_eq!(
        send(&mut service, "w", &publish)[0]["error"],
        "relay list unavailable"
    );
    assert_eq!(pool.0.lock().unwrap().signed, 1);
    let read = json!({"type":"outbox.getEvent","id":"one","eventId":event()["id"]});
    assert!(send(&mut service, "w", &read).is_empty());
    assert!(drain(&mut service).is_empty());
    pool.emit(0, RelayDelivery::event(event()));
    pool.emit(0, RelayDelivery::Eose);
    let replies = drain(&mut service);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].0, "w");
    assert_eq!(replies[0].1["result"]["event"], event());
    assert_eq!(replies[0].1["id"], "one");
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("FW-OUTBOX-LEGACY-001"));
    assert!(warnings[0].contains("RuntimeAdapter.permissions"));
    assert!(warnings[0].contains("once per service instance"));
    assert!(!warnings[0].contains("draft"));
}

#[test]
fn subscriptions_and_pending_queries_end_on_replacement_or_revocation() {
    let pool = Pool::default();
    let mut service = pool.service();
    let subscribe = subscribe();
    send(&mut service, "w", &subscribe);
    send(&mut service, "w:other", &subscribe);
    pool.emit(0, RelayDelivery::event(event()));
    send(&mut service, "w", &subscribe);
    assert!(!pool.emit(0, RelayDelivery::Eose));
    service.on_capability_revoked("w", Some("outbox:write"));
    pool.emit(2, RelayDelivery::event(event()));
    let delivered = drain(&mut service);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].0, "w");
    assert_eq!(delivered[0].1["subId"], "news");
    service.on_capability_revoked("w", Some("outbox:read"));
    assert!(!pool.emit(2, RelayDelivery::Eose));
    assert!(pool.emit(1, RelayDelivery::event(event())));
    assert_eq!(drain(&mut service)[0].0, "w:other");
    let close = json!({"type":"outbox.close","subId":"news"});
    for _ in 0..2 {
        assert_eq!(
            send(&mut service, "w:other", &close),
            [json!({"type":"outbox.closed","subId":"news"})]
        );
    }
    let query = json!({"type":"outbox.query","filters":{"kinds":[1]},"id":"same"});
    send(&mut service, "w", &query);
    send(&mut service, "w", &query);
    assert!(!pool.emit(3, RelayDelivery::event(event())));
    service.on_permission_revoked("w");
    assert!(!pool.emit(4, RelayDelivery::event(event())));
    send(&mut service, "w", &subscribe);
    service.on_unregistered();
    assert!(!pool.emit(5, RelayDelivery::event(event())));
    assert_eq!(pool.0.lock().unwrap().closed, 6);
    assert!(drain(&mut service).is_empty());
}

fn register(runtime: &mut Runtime) {
    runtime.register_session(
        SessionEntry::new("w", "chat", "a".repeat(64))
            .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64)))
            .with_domains(["outbox"]),
    );
}

#[test]
fn runtime_polls_deferred_replies_and_pushes_only_for_the_original_registration() {
    let pool = Pool::default();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(
            RuntimePermissions::new(PermissionAdapter {
                default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
                ..Default::default()
            })
            .unwrap(),
        ),
        ..Default::default()
    });
    let selected = Pool::default();
    let queries = Pool::default();
    let read = selected.clone();
    let query = queries.clone();
    let mut options = OutboxServiceOptions::new(pool.router());
    options.get_read_router = Some(Box::new(move |window, ctx| {
        assert_eq!(window, "w");
        assert_eq!(ctx.unwrap().resolve_d_tag(window).as_deref(), Some("chat"));
        Some(Box::new(read.router()))
    }));
    options.get_query_router = Some(Box::new(move |_, _| Some(Box::new(query.router()))));
    runtime.register_service("outbox", create_outbox_service(options));
    register(&mut runtime);
    let request = json!({"type":"outbox.query","id":"q","filters":[false,{"kinds":[1]}],"options":{"limit":5}});
    assert!(runtime.handle_message("w", &request).is_empty());
    assert!(runtime.handle_message("w", &subscribe()).is_empty());
    assert!(pool.0.lock().unwrap().callbacks.is_empty());
    queries.emit(0, RelayDelivery::event(event()));
    queries.emit(0, RelayDelivery::Eose);
    selected.emit(0, RelayDelivery::event(event()));
    let delivered = runtime.poll();
    assert_eq!(delivered.len(), 2);
    assert!(
        delivered
            .iter()
            .any(|d| d.message["events"][0]["event"] == event())
    );
    assert!(
        delivered
            .iter()
            .any(|d| d.message["result"]["event"] == event())
    );
    selected.emit(0, RelayDelivery::Closed(None));
    let closed = runtime.poll();
    assert_eq!(closed[0].message["type"], "outbox.closed");
    assert_eq!(closed[0].message["reason"], "relay list unavailable");
    runtime.handle_message("w", &subscribe());
    selected.emit(1, RelayDelivery::event(event()));
    register(&mut runtime);
    assert!(runtime.poll().is_empty());
    assert!(!selected.emit(1, RelayDelivery::Eose));
}

#[test]
fn retiring_the_service_lease_stops_pending_events_before_the_next_poll() {
    let pool = Pool::default();
    let mut runtime = Runtime::default();
    let session = SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["outbox"]);
    let identity = session.identity();
    runtime.register_session(session);
    runtime.register_service("outbox", pool.service());
    assert!(runtime.handle_message("w", &subscribe()).is_empty());
    assert!(pool.emit(0, RelayDelivery::event(event())));
    // Changing the same domain's grants retires the captured service lease,
    // even when the host still allows new reads.
    assert!(runtime.revoke(&identity, "outbox:write"));
    assert!(runtime.poll().is_empty());
    assert!(!pool.emit(0, RelayDelivery::Eose));
}
