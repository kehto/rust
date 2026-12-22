use super::super::lower_hex;
use super::service::check;
use super::*;
use kehto_runtime::ApprovalSignal;
use nostr::types::Timestamp;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A normalized NDR rumor after authentication by the host Double Ratchet runtime.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NdrRumorLike {
    /// Runtime-assigned stable ID.
    pub id: String,
    /// Optional device identity. The authenticated session supplies the sender.
    pub pubkey: Option<String>,
    /// Unix seconds. Absent timestamps use receipt time.
    pub created_at: Option<u64>,
    /// Decrypted incoming text, when present.
    pub content: Option<String>,
}

/// The runtime supplies the authenticated peer separately from the rumor.
pub type NdrSessionListener = Arc<dyn Fn(NdrRumorLike, &str) + Send + Sync>;

/// Structural boundary to a host-managed Nostr Double Ratchet runtime. The host
/// owns device enrollment, authenticated sessions, relay IO and encrypted storage.
pub trait NdrRuntimeLike: Send {
    /// Declare relay origins for approval, or leave scoped operations unavailable.
    fn plan_relays(&self, _operation: DmRelayOperation) -> Vec<String> {
        vec![]
    }
    /// Establish a session for one peer if the runtime requires preparation.
    fn setup_user(
        &mut self,
        _recipient: &str,
        _owner: &str,
        _relays: &[String],
        _signal: &ApprovalSignal,
    ) -> DmResult<()> {
        Ok(())
    }
    /// Encrypt and send within the authorized session.
    fn send_message(
        &mut self,
        recipient: &str,
        content: &str,
        owner: &str,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<NdrRumorLike>;
    /// Observe authenticated session events and return a physical detach handle.
    fn on_session_event(&mut self, listener: NdrSessionListener) -> DmResult<DmDetach>;
    /// Close device resources once.
    fn close(&mut self) {}
}

/// Account and Double Ratchet runtime supplied by the host.
pub struct NdrDmAdapterOptions {
    /// Host implementation.
    pub runtime: Box<dyn NdrRuntimeLike>,
    /// Public identity bound to the active runtime.
    pub owner_pubkey: String,
    /// Account-local history.
    pub store: DmMemoryStore,
    /// Current availability as reported by status.
    pub available: bool,
}

impl NdrDmAdapterOptions {
    /// Attach an authenticated account to an existing runtime.
    pub fn new(runtime: impl NdrRuntimeLike + 'static, owner_pubkey: impl Into<String>) -> Self {
        Self {
            runtime: Box::new(runtime),
            owner_pubkey: owner_pubkey.into(),
            store: Default::default(),
            available: true,
        }
    }
}

#[derive(Clone)]
struct Receiver {
    request: DmSubscribeRequest,
    signal: ApprovalSignal,
    listener: DmListener,
}

#[derive(Default)]
struct Session {
    closed: bool,
    live: BTreeMap<String, Receiver>,
}

/// A Double Ratchet adapter bound to one account.
pub struct NdrDmAdapter {
    options: NdrDmAdapterOptions,
    session: Arc<Mutex<Session>>,
    detach: Option<DmDetach>,
}

/// Subscribe once to authenticated host session events and fan them out to
/// approved NAP-DM listeners. A single NDR send addresses exactly one peer.
pub fn create_ndr_dm_adapter(mut options: NdrDmAdapterOptions) -> DmResult<NdrDmAdapter> {
    if !lower_hex(&options.owner_pubkey) {
        return Err("not signed in");
    }
    let owner = options.owner_pubkey.clone();
    let store = options.store.clone();
    let session = Arc::new(Mutex::new(Session::default()));
    let active = session.clone();
    let detach = options
        .runtime
        .on_session_event(Arc::new(move |event, from| {
            if event.id.is_empty() || !lower_hex(from) {
                return;
            }
            let (message, listeners) = {
                let session = active
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if session.closed {
                    return;
                }
                let peers = [owner.clone(), from.into()];
                let message = store.upsert_message(
                    DmMessage {
                        id: event.id,
                        conversation_id: store.conversation_id_for(&peers),
                        sender_pubkey: from.into(),
                        created_at: event
                            .created_at
                            .unwrap_or_else(|| Timestamp::now().as_secs()),
                        content: event.content.unwrap_or_default(),
                        status: DmMessageStatus::Received,
                    },
                    &peers,
                );
                (message, session.live.values().cloned().collect::<Vec<_>>())
            };
            for receiver in listeners {
                if !receiver.signal.aborted() && receiver.request.accepts(&message) {
                    (receiver.listener)(message.clone());
                }
            }
        }))?;
    Ok(NdrDmAdapter {
        options,
        session,
        detach: Some(detach),
    })
}

impl DmAdapter for NdrDmAdapter {
    fn status(&self) -> DmResult<DmStatus> {
        Ok(DmStatus::provider(
            "ndr",
            Some(self.options.owner_pubkey.clone()),
            self.options.available && self.detach.is_some(),
            &["double-ratchet"],
        ))
    }

    fn plan_relays(&self, op: DmRelayOperation) -> Vec<String> {
        self.options.runtime.plan_relays(op)
    }

    fn conversations_with_relays(
        &mut self,
        query: &DmConversationQuery,
        _: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmConversationPage> {
        check(signal)?;
        Ok(self.options.store.conversations(query))
    }

    fn messages_with_relays(
        &mut self,
        query: &DmMessageQuery,
        _: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmMessagePage> {
        check(signal)?;
        Ok(self.options.store.messages(query))
    }

    fn send_with_relays(
        &mut self,
        request: &DmSendRequest,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        check(signal)?;
        if self.detach.is_none() {
            return Err("unavailable");
        }
        request.validate()?;
        let [recipient] = request.recipients.as_slice() else {
            return Err("unsupported");
        };
        let owner = &self.options.owner_pubkey;
        let runtime = &mut self.options.runtime;
        runtime.setup_user(recipient, owner, relays, signal)?;
        check(signal)?;
        let sent = runtime.send_message(recipient, &request.content, owner, relays, signal)?;
        check(signal)?;
        let store = &self.options.store;
        let peers = [owner.clone(), recipient.clone()];
        let message = store.upsert_message(
            DmMessage {
                id: request.client_message_id.clone().unwrap_or(sent.id),
                conversation_id: request
                    .conversation_id
                    .clone()
                    .unwrap_or_else(|| store.conversation_id_for(&peers)),
                sender_pubkey: owner.clone(),
                created_at: sent
                    .created_at
                    .unwrap_or_else(|| Timestamp::now().as_secs()),
                content: request.content.clone(),
                status: DmMessageStatus::Sent,
            },
            &peers,
        );
        Ok(DmSendResult { ok: true, message })
    }

    fn subscribe_with_relays(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
        _: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        check(signal)?;
        if self.detach.is_none() {
            return Err("unavailable");
        }
        let subscription_id = super::next_id("ndr");
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .live
            .insert(
                subscription_id.clone(),
                Receiver {
                    listener,
                    request: request.clone(),
                    signal: signal.clone(),
                },
            );
        Ok(DmSubscription { subscription_id })
    }

    fn unsubscribe(&mut self, id: &str) -> DmResult<DmOk> {
        let sub = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .live
            .remove(id);
        if let Some(sub) = &sub {
            sub.signal.cancel();
        }
        Ok(DmOk { ok: sub.is_some() })
    }

    fn close(&mut self) {
        if let Some(detach) = self.detach.take() {
            let mut state = self
                .session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.closed = true;
            for receiver in state.live.values() {
                receiver.signal.cancel();
            }
            state.live.clear();
            drop(state);
            detach.unsubscribe();
            self.options.runtime.close();
        }
    }
}

impl Drop for NdrDmAdapter {
    fn drop(&mut self) {
        self.close();
    }
}
