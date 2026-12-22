//! NAP-CVM #31 at 28cf1bd. Exercise the real transport with an in-memory
//! relay and a separate signer. The relay never sees the MCP plaintext.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use nostr::prelude::{
    Event, EventBuilder, FinalizeEvent, Keys, Kind, Nip44, PublicKey, Tag, Timestamp,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

type Receiver = Arc<dyn Fn(Event) + Send + Sync>;
type Service = CvmService<NostrCvmTransport<Relay>>;

#[derive(Clone)]
struct Outbound {
    client: PublicKey,
    message: Value,
    event_id: String,
    ephemeral: bool,
    mode: Option<String>,
}

#[derive(Default)]
struct Log {
    sent: Vec<Outbound>,
    received: BTreeMap<PublicKey, Receiver>,
    closed: usize,
    reject_subscription: bool,
    announcements: Vec<Event>,
    queries: Vec<CvmNostrFilter>,
}

#[derive(Clone)]
struct Relay {
    server: Keys,
    state: Arc<Mutex<Log>>,
    elapsed: Arc<AtomicU64>,
}

struct Stop(Arc<Mutex<Log>>);
impl CvmSubCloser for Stop {
    fn close(&mut self) {
        self.0.lock().unwrap().closed += 1;
    }
}

impl CvmRelayPool for Relay {
    async fn query(
        &self,
        origins: &[String],
        filter: &CvmNostrFilter,
        execution: &CvmTransportExecution,
    ) -> CvmResult<Vec<Event>> {
        execution.check()?;
        assert_eq!(origins, ["wss://relay.example"]);
        self.log().queries.push(filter.clone());
        Ok(self.log().announcements.clone())
    }
    fn subscribe(
        &self,
        origins: &[String],
        filter: &CvmNostrFilter,
        receive: Receiver,
    ) -> CvmResult<Box<dyn CvmSubCloser>> {
        assert_eq!(origins, ["wss://relay.example"]);
        assert_eq!(filter.kinds, [1059, 21059]);
        assert!(filter.limit.is_none());
        if self.log().reject_subscription {
            return Err(CvmTransportError::ProviderUnavailable);
        }
        let client = filter.recipient.unwrap();
        assert_ne!(client, self.server.public_key());
        assert!(self.log().received.insert(client, receive).is_none());
        Ok(Box::new(Stop(self.state.clone())))
    }
    async fn publish(
        &self,
        origins: &[String],
        event: Event,
        execution: &CvmTransportExecution,
    ) -> CvmResult<()> {
        execution.check()?;
        assert_eq!(origins, ["wss://relay.example"]);
        event.verify().unwrap();
        assert!(matches!(event.kind.as_u16(), 1059 | 21059));
        let content = self
            .server
            .nip44_decrypt(&event.pubkey, &event.content)
            .unwrap();
        let inner = Event::from_json(content).unwrap();
        inner.verify().unwrap();
        assert_eq!(inner.kind.as_u16(), 25910);
        assert_ne!(inner.pubkey, event.pubkey);
        let ephemeral = event.kind.as_u16() == 21059;
        assert_eq!(
            inner
                .tags
                .iter()
                .any(|tag| tag.kind() == "support_encryption_ephemeral"),
            ephemeral
        );
        for advertised in [
            "support_encryption",
            "support_open_stream",
            "support_oversized_transfer",
        ] {
            assert!(inner.tags.iter().any(|t| t.kind() == advertised));
        }
        let mut state = self.log();
        assert!(state.received.contains_key(&inner.pubkey));
        state.sent.push(Outbound {
            client: inner.pubkey,
            message: serde_json::from_str(&inner.content).unwrap(),
            event_id: event.id.to_hex(),
            ephemeral,
            mode: inner
                .tags
                .iter()
                .find(|t| t.kind() == "payment_interaction")
                .and_then(|t| t.content())
                .map(str::to_owned),
        });
        Ok(())
    }
}

fn wrap(client: PublicKey, inner: &Event) -> Event {
    let signer = Keys::generate();
    let payload = signer.nip44_encrypt(&client, &inner.as_json()).unwrap();
    EventBuilder::new(Kind::from(21059), payload)
        .tag(Tag::public_key(client))
        .finalize(&signer)
        .unwrap()
}

impl Relay {
    fn new() -> Self {
        Self {
            server: Keys::generate(),
            state: Arc::default(),
            elapsed: Arc::default(),
        }
    }
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.state.lock().unwrap()
    }
    fn last(&self) -> Outbound {
        self.log().sent.last().unwrap().clone()
    }
    fn service(&self, ephemeral: bool) -> Service {
        let mut opts = NostrCvmTransportOptions::new(self.clone());
        opts.default_relays = vec![
            "wss://RELAY.example:443/".into(),
            "wss://relay.example".into(),
        ];
        opts.ephemeral_wrap = ephemeral;
        opts.stream_idle_timeout = Duration::from_secs(2);
        opts.stream_probe_timeout = Duration::from_secs(1);
        let transport = create_nostr_cvm_transport(opts).unwrap();
        let now = Instant::now();
        let elapsed = self.elapsed.clone();
        let options = CvmServiceOptions::new(transport)
            .with_clock(move || now + Duration::from_millis(elapsed.load(Ordering::Acquire)));
        create_cvm_service(options).unwrap()
    }
    fn at(&self, millis: u64) {
        self.elapsed.store(millis, Ordering::Release)
    }
    fn request(&self, id: u64, method: &str) -> Value {
        json!({"type":"cvm.request","id":format!("r{id}"),"server":{"pubkey":self.server.public_key().to_hex()},"message":{"jsonrpc":"2.0","id":id,"method":method}})
    }
    fn receiver(&self, request: &Outbound) -> Receiver {
        self.log().received[&request.client].clone()
    }
    fn inner(&self, request: &Outbound, message: Value) -> Event {
        EventBuilder::new(Kind::from(25910), message.to_string())
            .tag(Tag::public_key(request.client))
            .tag(Tag::custom("e", [request.event_id.as_str()]))
            .finalize(&self.server)
            .unwrap()
    }
    fn deliver(&self, request: &Outbound, message: Value) {
        self.receiver(request)(wrap(request.client, &self.inner(request, message)));
    }
    fn result(&self, request: &Outbound) {
        self.deliver(
            request,
            json!({"jsonrpc":"2.0","id":request.message["id"],"result":{"content":[]}}),
        );
    }
    fn start(&self, service: &mut Service, id: u64) -> Outbound {
        assert!(handle(service, "a", self.request(id, "tools/call")).is_empty());
        self.last()
    }
    fn frame(&self, request: &Outbound, progress: u64, kind: &str, mut frame: Value) {
        frame["type"] = json!(kind);
        self.deliver(request,json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":request.message["params"]["_meta"]["progressToken"],"progress":progress,"cvm":frame}}));
    }
    fn stream(&self, request: &Outbound, progress: u64, frame: Value) {
        self.frame(request, progress, "open-stream", frame)
    }
    fn transfer(&self, request: &Outbound, progress: u64, frame: Value) {
        self.frame(request, progress, "oversized-transfer", frame)
    }
}

fn handle(service: &mut Service, window: &str, message: Value) -> Vec<Value> {
    let mut replies = vec![];
    service.handle_message(window, &message, &mut |m| replies.push(m));
    replies
}
fn drain(service: &mut Service) -> Vec<Value> {
    let mut replies = vec![];
    service.drain_messages(&mut |w, m| {
        assert_eq!(w, "a");
        replies.push(m)
    });
    replies
}

#[path = "cvm_nostr/progress.rs"]
mod progress;
#[path = "cvm_nostr/session.rs"]
mod session;
