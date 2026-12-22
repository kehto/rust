use std::collections::{BTreeMap, VecDeque};
use std::future::poll_fn;
use std::sync::{
    Arc, Mutex,
    atomic::AtomicUsize,
    mpsc::{self, SyncSender},
};
use std::task::Poll;

use ::nostr::prelude::{Event, EventId, Keys, PublicKey};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::{
    CvmPayment, CvmRequestHandle, CvmResult, CvmTransportError::*, CvmTransportExecution,
    McpMessageForm, mcp_message_form, transport::lock,
};
use super::{
    CvmNostrFilter, CvmRelayPool, CvmSubCloser, NostrCvmTransportOptions, progress::Progress, wire,
};

struct Inbox(mpsc::Receiver<Value>);

impl Inbox {
    fn drain(&mut self) -> impl Iterator<Item = Value> + '_ {
        self.0.try_iter().take(256)
    }
}

struct Request {
    handle: Option<CvmRequestHandle>,
    event_id: String,
    token: Option<Value>,
    messages: SyncSender<Value>,
    overflow: bool,
}

struct Pending<'a> {
    client: &'a Client,
    id: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        lock(&self.client.pending).remove(&self.id);
    }
}

#[derive(Default, Clone, Copy)]
enum Init {
    #[default]
    New,
    Starting,
    Ready,
}

// CEP-8 and CEP-35 negotiate on the first direct exchange even without
// MCP initialization. A fixed mode keeps concurrent invocations independent.
// Both lifecycles fail closed on payment because this client holds no funds.
#[derive(Default)]
enum PaymentInteraction {
    #[default]
    New,
    Requested,
    Explicit,
    Transparent,
}

struct InitGuard<'a>(&'a Mutex<Init>);

impl Drop for InitGuard<'_> {
    fn drop(&mut self) {
        let mut state = lock(self.0);
        if matches!(*state, Init::Starting) {
            *state = Init::New;
        }
    }
}

pub(super) struct Client {
    keys: Keys,
    server: PublicKey,
    events: CvmTransportExecution,
    subscriptions: Mutex<BTreeMap<Vec<String>, Box<dyn CvmSubCloser>>>,
    seen: Mutex<VecDeque<EventId>>,
    pending: Mutex<BTreeMap<String, Request>>,
    init: Mutex<Init>,
    payment: Mutex<PaymentInteraction>,
    transfers: Arc<AtomicUsize>,
}

impl Client {
    pub fn new(
        server: PublicKey,
        events: CvmTransportExecution,
        transfers: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            keys: Keys::generate(),
            server,
            events,
            subscriptions: Mutex::default(),
            seen: Mutex::default(),
            pending: Mutex::default(),
            init: Mutex::default(),
            payment: Mutex::default(),
            transfers,
        }
    }

    pub fn subscribe(
        self: &Arc<Self>,
        pool: &impl CvmRelayPool,
        relays: &[String],
    ) -> CvmResult<()> {
        if lock(&self.subscriptions).contains_key(relays) {
            return Ok(());
        }
        let filter = CvmNostrFilter {
            kinds: vec![1059, 21059],
            recipient: Some(self.keys.public_key()),
            limit: None,
        };
        let this = Arc::downgrade(self);
        let subscription = pool.subscribe(
            relays,
            &filter,
            Arc::new(move |event| {
                if let Some(client) = this.upgrade() {
                    client.accept(event);
                }
            }),
        )?;
        lock(&self.subscriptions).insert(relays.to_vec(), subscription);
        Ok(())
    }

    fn accept(&self, event: Event) {
        let Some(wire::Incoming {
            message,
            reference,
            explicit_gating,
        }) = wire::unwrap_event(&self.keys, self.server, &event)
        else {
            return;
        };
        let mut seen = lock(&self.seen);
        if seen.contains(&event.id) {
            return;
        }
        seen.push_back(event.id);
        if seen.len() > 512 {
            seen.pop_front();
        }
        drop(seen);
        let mut interaction = lock(&self.payment);
        if matches!(*interaction, PaymentInteraction::Requested) {
            *interaction = if explicit_gating {
                PaymentInteraction::Explicit
            } else {
                PaymentInteraction::Transparent
            };
        }
        drop(interaction);
        let mut pending = lock(&self.pending);
        let route = match message["method"].as_str() {
            None => message["id"].as_str().and_then(|id| pending.get_mut(id)),
            Some("notifications/progress") => {
                let token = message["params"].get("progressToken");
                pending
                    .values_mut()
                    .find(|r| r.token.is_some() && r.token.as_ref() == token)
            }
            Some("notifications/payment_required") => pending
                .values_mut()
                .find(|r| Some(&r.event_id) == reference.as_ref()),
            Some(method) if method.starts_with("notifications/payment_") => None,
            Some(_) => {
                drop(pending);
                self.events.emit(message);
                return;
            }
        };
        if let Some(request) = route {
            if request.messages.try_send(message).is_err() {
                request.overflow = true;
            }
            drop(pending);
            self.events.wake();
        }
    }

    pub fn correlation(&self, handle: CvmRequestHandle) -> Option<String> {
        lock(&self.pending)
            .iter()
            .find(|(_, r)| r.handle == Some(handle))
            .map(|(id, _)| id.clone())
    }

    pub async fn initialize<P: CvmRelayPool>(
        &self,
        opts: &NostrCvmTransportOptions<P>,
        payment: CvmPayment,
        relays: &[String],
        execution: &CvmTransportExecution,
    ) -> CvmResult<()> {
        let guard = poll_fn(|_| {
            let mut state = lock(&self.init);
            match *state {
                Init::Ready => Poll::Ready(None),
                Init::Starting => Poll::Pending,
                Init::New => {
                    *state = Init::Starting;
                    Poll::Ready(Some(InitGuard(&self.init)))
                }
            }
        })
        .await;
        let Some(_guard) = guard else {
            return Ok(());
        };
        let init = json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":opts.client_name,"version":opts.client_version}
        }});
        let response = self.exchange(opts, relays, &init, execution, false).await?;
        if response["error"]["code"] == -32042
            || response["method"] == "notifications/payment_required"
        {
            return Err(payment.unsupported());
        }
        if response.get("result").is_none() {
            return Err(InitializationFailed);
        }
        self.publish(
            opts,
            relays,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            execution,
        )
        .await?;
        *lock(&self.init) = Init::Ready;
        Ok(())
    }

    fn wrap(&self, message: &Value, ephemeral: bool) -> CvmResult<(Event, bool)> {
        let mut payment = lock(&self.payment);
        let first = matches!(*payment, PaymentInteraction::New);
        let event = wire::wrap(&self.keys, self.server, message, ephemeral, first)?;
        if first {
            *payment = PaymentInteraction::Requested;
        }
        Ok((event, first))
    }

    pub async fn publish<P: CvmRelayPool>(
        &self,
        opts: &NostrCvmTransportOptions<P>,
        relays: &[String],
        message: &Value,
        execution: &CvmTransportExecution,
    ) -> CvmResult<()> {
        execution.check()?;
        let (event, _) = self.wrap(message, opts.ephemeral_wrap)?;
        execution.check()?;
        opts.pool.publish(relays, event, execution).await
    }

    pub async fn send<P: CvmRelayPool>(
        &self,
        opts: &NostrCvmTransportOptions<P>,
        relays: &[String],
        message: &Value,
        execution: &CvmTransportExecution,
    ) -> CvmResult<Value> {
        self.exchange(opts, relays, message, execution, true).await
    }

    async fn exchange<P: CvmRelayPool>(
        &self,
        opts: &NostrCvmTransportOptions<P>,
        relays: &[String],
        message: &Value,
        execution: &CvmTransportExecution,
        user: bool,
    ) -> CvmResult<Value> {
        execution.check()?;
        let id = Uuid::new_v4().to_string();
        let mut outgoing = message.clone();
        outgoing["id"] = json!(id);
        let token = progress_token(&mut outgoing, &id)?;
        let (event, first) = self.wrap(&outgoing, opts.ephemeral_wrap)?;
        let (tx, rx) = mpsc::sync_channel(256);
        let mut inbox = Inbox(rx);
        {
            let mut pending = lock(&self.pending);
            if token.is_some() && pending.values().any(|r| r.token == token) {
                return Err(InvalidMessage);
            }
            pending.insert(
                id.clone(),
                Request {
                    handle: user.then_some(execution.handle),
                    event_id: event.id.to_hex(),
                    token,
                    messages: tx,
                    overflow: false,
                },
            );
        }
        let guard = Pending {
            client: self,
            id: id.clone(),
        };
        execution.check()?;
        opts.pool.publish(relays, event, execution).await?;
        let mut progress = Progress::new(&self.transfers);
        loop {
            let next = poll_fn(|_| {
                execution.check()?;
                if lock(&self.pending)
                    .get(&guard.id)
                    .is_some_and(|r| r.overflow)
                {
                    return Poll::Ready(Err(ProviderUnavailable));
                }
                if let Some(control) = progress.control(
                    execution.now(),
                    opts.stream_idle_timeout,
                    opts.stream_probe_timeout,
                ) {
                    return Poll::Ready(Ok(Next::Publish(control)));
                }
                for received in inbox.drain() {
                    if let Some(m) = progress.receive(received, execution) {
                        if m["method"] == "notifications/payment_required" {
                            return Poll::Ready(Ok(Next::Complete(m)));
                        }
                        if m["id"] == id && mcp_message_form(&m) == Some(McpMessageForm::Response) {
                            return Poll::Ready(Ok(Next::Complete(m)));
                        }
                    }
                    if let Some(control) = progress.control(
                        execution.now(),
                        opts.stream_idle_timeout,
                        opts.stream_probe_timeout,
                    ) {
                        return Poll::Ready(Ok(Next::Publish(control)));
                    }
                }
                Poll::Pending
            })
            .await?;
            match next {
                Next::Publish(control) => self.publish(opts, relays, &control, execution).await?,
                Next::Complete(mut result) => {
                    // A server can reject the requested interaction mode before
                    // invoking the tool. Never replay it under broader authority.
                    if first
                        && result["error"]["code"] == -32602
                        && result["error"]["data"]["requested"] == "explicit_gating"
                    {
                        return Err(PaymentRequired);
                    }
                    result["id"] = message["id"].clone();
                    return Ok(result);
                }
            }
        }
    }
}

enum Next {
    Publish(Value),
    Complete(Value),
}

fn progress_token(message: &mut Value, id: &str) -> CvmResult<Option<Value>> {
    if message["params"]
        .get("_meta")
        .is_some_and(|v| !v.is_object())
    {
        return Err(InvalidMessage);
    }
    if let Some(token) = message["params"]["_meta"].get("progressToken") {
        if token.is_number() || token.as_str().is_some_and(|s| !s.is_empty()) {
            return Ok(Some(token.clone()));
        }
        return Err(InvalidMessage);
    }
    if message["method"] == "tools/call" {
        message["params"]["_meta"]["progressToken"] = json!(id);
        return Ok(Some(json!(id)));
    }
    Ok(None)
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut subscriptions = lock(&self.subscriptions);
        for sub in subscriptions.values_mut() {
            sub.close();
        }
    }
}
