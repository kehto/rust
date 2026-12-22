//! Exercise both real relay services through the shell's native worker link.
//! Protocol vectors follow napplet/naps NAP-RELAY PR 2 at 9f30b35. The event
//! also drives kehto-nip's manifest verification tests.

use kehto_runtime::{
    ApprovalAnswer, Delivery, PermissionAdapter, PermissionAdmissionRequest, PermissionLifetime,
    RelaySubscriptionHandle, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
    SessionToken,
};
use kehto_services::{
    CacheServiceOptions, CoordinatedRelayOptions, RelayCallback, RelayDelivery,
    RelayPoolServiceOptions, create_coordinated_relay, create_relay_pool_service,
};
use kehto_shell::{
    RuntimeWorker, RuntimeWorkerOptions, ServiceWorkerFailure, ServiceWorkerOptions, ShellRuntime,
    start_runtime_worker,
};
use serde_json::{Value, json};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const SCOPED: &str = "wss://relay.example.com";
const SELECTED: &str = "wss://pool.example.com";
const TIMEOUT: Duration = Duration::from_secs(5);

fn event() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/nip/tests/fixtures/named.json"
    ))
    .unwrap()
}

fn entry() -> SessionEntry {
    let source = event();
    SessionEntry::new("tab", "verified", source["tags"][1][1].as_str().unwrap())
        .with_domains(["relay"])
        .with_manifest_key(format!(
            "nip5d:35129:{}:verified",
            source["pubkey"].as_str().unwrap()
        ))
}

fn subscribe(id: &str) -> Value {
    json!({"type":"relay.subscribe","id":format!("open-{id}"),"subId":id,"filters":[{"kinds":[35129]}]})
}

fn close(id: &str) -> Value {
    json!({"type":"relay.close","id":format!("close-{id}"),"subId":id})
}

struct Subscription {
    callback: RelayCallback,
    urls: Vec<String>,
    hint: bool,
    filters: Vec<Value>,
}

struct Pool {
    fail_planning: Arc<AtomicBool>,
    selected: Sender<Vec<Value>>,
    subscribed: Sender<Subscription>,
    release: Option<Receiver<()>>,
    closed: Sender<()>,
}

impl RelayPoolServiceOptions for Pool {
    fn select_relay_tier(&mut self, filters: &[Value]) -> Vec<String> {
        assert!(
            !self.fail_planning.load(Ordering::Acquire),
            "relay actor failed"
        );
        self.selected.send(filters.to_vec()).unwrap();
        if let Some(release) = self.release.take() {
            release.recv_timeout(TIMEOUT).unwrap();
        }
        vec![SELECTED.into()]
    }

    fn subscribe(
        &mut self,
        filters: &[Value],
        callback: RelayCallback,
        urls: &[String],
        hint: bool,
    ) -> Result<RelaySubscriptionHandle, String> {
        self.subscribed
            .send(Subscription {
                callback,
                urls: urls.to_vec(),
                hint,
                filters: filters.to_vec(),
            })
            .unwrap();
        let closed = self.closed.clone();
        Ok(RelaySubscriptionHandle::new(move || {
            let _ = closed.send(());
        }))
    }

    fn publish_to_relays(&mut self, _: &[String], _: &Value) -> Result<(), String> {
        panic!("a read must never trigger a publish")
    }

    fn is_available(&self) -> bool {
        true
    }
}

struct Cache(Sender<Vec<Value>>);

impl CacheServiceOptions for Cache {
    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String> {
        self.0.send(filters.to_vec()).unwrap();
        Ok(vec![event()])
    }

    fn store(&mut self, stored: &Value) -> Result<(), String> {
        assert_eq!(stored, &event());
        Ok(())
    }

    fn is_available(&self) -> bool {
        true
    }
}

struct Host {
    wake: Receiver<()>,
    failures: Receiver<ServiceWorkerFailure>,
    fail_planning: Arc<AtomicBool>,
    worker: RuntimeWorker,
    token: SessionToken,
    selected: Receiver<Vec<Value>>,
    subscribed: Receiver<Subscription>,
    cached: Receiver<Vec<Value>>,
    closed: Receiver<()>,
}

fn register(worker: &mut RuntimeWorker) -> SessionToken {
    let registration = entry();
    let proof = worker
        .prepare_admission(
            &registration.window_id,
            &registration.identity(),
            registration.permission_principal.clone().unwrap(),
            &PermissionAdmissionRequest {
                available: vec!["relay".into()],
                required: vec!["relay".into()],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(proof.is_admitted());
    worker
        .register_admitted_session(registration, &proof)
        .unwrap()
}

impl Host {
    fn new(coordinated: bool, release: Option<Receiver<()>>) -> Self {
        let (select, selected) = mpsc::channel();
        let (sub, subscribed) = mpsc::channel();
        let (cache, cached) = mpsc::channel();
        let (close, closed) = mpsc::channel();
        let fail_planning = Arc::new(AtomicBool::new(false));
        let pool = Pool {
            fail_planning: fail_planning.clone(),
            selected: select,
            subscribed: sub,
            release,
            closed: close,
        };
        let service = if coordinated {
            create_coordinated_relay(CoordinatedRelayOptions::new(pool, Cache(cache)))
        } else {
            create_relay_pool_service(pool)
        };
        let permissions = RuntimePermissions::new(PermissionAdapter {
            prompt: Some(Box::new(|_| {
                ApprovalAnswer::Allow(PermissionLifetime::Session)
            })),
            ..Default::default()
        })
        .unwrap();
        let (notify, wake) = mpsc::channel();
        let runtime = Runtime::new(RuntimeAdapter {
            on_deliveries_pending: Some(Arc::new(move || {
                let _ = notify.send(());
            })),
            permissions: Some(permissions),
            ..Default::default()
        });
        let (report, failures) = mpsc::channel();
        let options = RuntimeWorkerOptions {
            on_service_worker_failed: Some(Arc::new(move |failure| {
                let _ = report.send(failure);
            })),
            ..Default::default()
        }
        .with_service("relay", ServiceWorkerOptions::new(service));
        let mut worker = start_runtime_worker(runtime, options).unwrap();
        let token = register(&mut worker);
        Self {
            wake,
            failures,
            fail_planning,
            worker,
            token,
            selected,
            subscribed,
            cached,
            closed,
        }
    }

    fn dispatch(&mut self, request: &Value) -> Vec<Delivery> {
        self.worker.handle_bound_message(&self.token, request)
    }

    fn open(&mut self, request: &Value) -> (Subscription, Vec<Delivery>) {
        let mut replies = self.dispatch(request);
        let start = Instant::now();
        loop {
            if let Ok(sub) = self.subscribed.try_recv() {
                return (sub, replies);
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "no subscription opened, replies {replies:?}"
            );
            replies.extend(self.worker.drain_deliveries());
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }

    fn collect(&mut self, mut replies: Vec<Delivery>, count: usize) -> Vec<Value> {
        let start = Instant::now();
        while replies.len() < count {
            assert!(start.elapsed() < TIMEOUT, "incomplete delivery {replies:?}");
            replies.extend(self.worker.drain_deliveries());
            std::thread::park_timeout(Duration::from_millis(1));
        }
        assert_eq!(replies.len(), count);
        replies
            .into_iter()
            .map(|reply| {
                assert_eq!(reply.token, self.token);
                reply.message
            })
            .collect()
    }
}

#[test]
fn scoped_reads_bypass_tier_selection_and_cache_in_both_reference_services() {
    for coordinated in [true, false] {
        let mut host = Host::new(coordinated, None);
        let mut request = subscribe("manifest");
        request["relay"] = json!(SCOPED);
        let (sub, replies) = host.open(&request);
        assert!(replies.is_empty());
        assert_eq!(sub.filters, [json!({"kinds":[35129]})]);
        assert_eq!(sub.urls, [SCOPED]);
        assert!(sub.hint);
        assert!(host.selected.try_recv().is_err());
        assert!(host.cached.try_recv().is_err());
        assert!((sub.callback)(RelayDelivery::event(event())));
        assert!((sub.callback)(RelayDelivery::Eose));
        assert_eq!(
            host.collect(replies, 2),
            [
                json!({"type":"relay.event","subId":"manifest","result":{"event":event(),"sidecar":{"relayHints":[SCOPED]}}}),
                json!({"type":"relay.eose","subId":"manifest"}),
            ]
        );
        assert_eq!(
            host.dispatch(&close("manifest"))[0].message["type"],
            "relay.closed"
        );
        host.closed.recv_timeout(TIMEOUT).unwrap();
        assert!(!(sub.callback)(RelayDelivery::Eose));
    }
}

#[test]
fn query_collects_until_eose_and_deduplicates_the_cached_event() {
    let mut host = Host::new(true, None);
    let request = json!({"type":"relay.query","id":"read","filters":[{"kinds":[35129]}]});
    let (sub, replies) = host.open(&request);
    assert_eq!(host.selected.try_recv().unwrap(), sub.filters);
    assert_eq!(host.cached.try_recv().unwrap(), sub.filters);
    assert!(!sub.hint);
    assert_eq!(sub.urls, [SELECTED]);
    assert!(replies.is_empty());
    assert!((sub.callback)(RelayDelivery::event(event())));
    assert!((sub.callback)(RelayDelivery::Eose));
    let result = host.collect(replies, 1);
    assert_eq!(result[0]["type"], "relay.query.result");
    assert_eq!(result[0]["id"], "read");
    assert_eq!(result[0]["events"].as_array().unwrap().len(), 1);
    assert_eq!(result[0]["events"][0]["event"], event());
    host.closed.recv_timeout(TIMEOUT).unwrap();
    assert!(!(sub.callback)(RelayDelivery::Eose));
}

#[test]
fn close_cancels_pending_selection_and_does_not_affect_a_reused_id() {
    let (release, stalled) = mpsc::channel();
    let mut host = Host::new(false, Some(stalled));
    assert!(host.dispatch(&subscribe("manifest")).is_empty());
    host.selected.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(
        host.dispatch(&close("manifest"))[0].message["type"],
        "relay.closed"
    );
    release.send(()).unwrap();
    let mut replacement = subscribe("manifest");
    replacement["relay"] = json!(SCOPED);
    let (sub, replies) = host.open(&replacement);
    assert!(sub.hint);
    assert_eq!(sub.urls, [SCOPED]);
    assert!((sub.callback)(RelayDelivery::Eose));
    assert_eq!(
        host.collect(replies, 1),
        [json!({"type":"relay.eose","subId":"manifest"})]
    );
    assert!(host.subscribed.try_recv().is_err());
}

#[test]
fn reused_window_cannot_receive_old_events_and_only_read_revocation_ends_the_stream() {
    let mut host = Host::new(false, None);
    let (old, replies) = host.open(&subscribe("manifest"));
    assert!(replies.is_empty());
    assert!(host.worker.destroy_bound_window(&host.token));
    host.closed.recv_timeout(TIMEOUT).unwrap();
    host.token = register(&mut host.worker);
    let (next, replies) = host.open(&subscribe("manifest"));
    assert!(!(old.callback)(RelayDelivery::event(event())));
    assert!(
        host.worker
            .sync_host_state(|runtime| runtime.revoke(&entry().identity(), "relay:write"))
            .unwrap()
    );
    assert!((next.callback)(RelayDelivery::Eose));
    assert_eq!(
        host.collect(replies, 1),
        [json!({"type":"relay.eose","subId":"manifest"})]
    );
    assert!(
        host.worker
            .sync_host_state(|runtime| runtime.revoke(&entry().identity(), "relay:read"))
            .unwrap()
    );
    assert_eq!(host.collect(Vec::new(), 1)[0]["type"], "relay.closed");
    host.closed.recv_timeout(TIMEOUT).unwrap();
    assert!(
        host.worker
            .sync_host_state(|runtime| runtime.grant(&entry().identity(), "relay:read"))
            .unwrap()
    );
    assert!(!(next.callback)(RelayDelivery::event(event())));
    assert!(host.worker.drain_deliveries().is_empty());
}

#[test]
fn service_failure_ends_live_work_once_and_keeps_the_runtime_bound() {
    let mut host = Host::new(false, None);
    let (active, replies) = host.open(&subscribe("manifest"));
    assert!(replies.is_empty());
    let query = |id: &str| json!({"type":"relay.query","id":id,"filters":[{"kinds":[35129]}]});
    let (reading, replies) = host.open(&query("reading"));
    assert!(replies.is_empty());
    assert!((reading.callback)(RelayDelivery::event(event())));
    host.fail_planning.store(true, Ordering::Release);
    let first = host.dispatch(&query("planning"));
    let failure = host.failures.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(failure.name, "relay");
    assert!(!failure.detail.contains("relay actor failed"));
    let terminal = host.collect(first, 3);
    assert!(terminal.contains(
        &json!({"type":"relay.closed","subId":"manifest","reason":"relay service unavailable"})
    ));
    assert!(terminal.contains(
        &json!({"type":"relay.query.result","id":"planning","error":"relay service unavailable"})
    ));
    // Web relay-query.ts ends an executing query on relay.closed without
    // disclosing the transport reason or the partial event list.
    assert!(terminal.contains(
        &json!({"type":"relay.query.result","id":"reading","error":"relay query closed"})
    ));
    assert!(host.worker.is_current(&host.token));
    assert!(host.worker.get_service_worker_stats().is_empty());
    assert!(host.worker.drain_deliveries().is_empty());
    assert!(!(active.callback)(RelayDelivery::Eose));
    assert!(!(reading.callback)(RelayDelivery::Eose));
    assert!(host.failures.try_recv().is_err());
}

#[test]
fn an_idle_host_can_wait_for_selection_and_live_events_without_polling() {
    let mut host = Host::new(false, None);
    assert!(host.dispatch(&subscribe("manifest")).is_empty());
    // The completed plan must wake the host before execution and network I/O.
    host.wake.recv_timeout(TIMEOUT).unwrap();
    assert!(host.worker.drain_deliveries().is_empty());
    let sub = host.subscribed.recv_timeout(TIMEOUT).unwrap();
    assert!((sub.callback)(RelayDelivery::event(event())));
    assert!((sub.callback)(RelayDelivery::Eose));
    let mut replies = Vec::new();
    let start = Instant::now();
    while replies.len() < 2 {
        host.wake
            .recv_timeout(TIMEOUT.saturating_sub(start.elapsed()))
            .unwrap();
        replies.extend(host.worker.drain_deliveries());
    }
    assert_eq!(replies[0].message["result"]["event"], event());
    assert_eq!(replies[1].message["type"], "relay.eose");
    host.worker.destroy();
    assert_eq!(
        host.failures.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    );
    host.closed.recv_timeout(TIMEOUT).unwrap();
    assert!(!(sub.callback)(RelayDelivery::Eose));
}
