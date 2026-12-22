use super::service::check;
use super::transport::{select, wire};
use super::*;
use indexmap::IndexSet;
use kehto_nip::NostrEvent;
use kehto_runtime::ApprovalSignal;
use nostr::{
    event::{Event, FinalizeEvent, Kind, Tag, UnsignedEvent},
    key::{Keys, PublicKey, SecretKey},
    nips::nip59::{GiftWrapBuilder, UnwrappedGift},
    types::Timestamp,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Host policy checked before the first NIP-17 encryption or publish.
pub type DmAuthorizeSend = dyn Fn(&DmSendRequest) -> bool + Send;

/// Host-only NIP-17 configuration. Never send these values to the applet.
pub struct Nip17DmAdapterOptions {
    /// Local secret held by rust-nostr.
    pub owner_secret_key: SecretKey,
    /// Host relay client.
    pub relay_pool: Arc<dyn DmRelayPool>,
    /// Fixed destinations. Empty selects the host relay tier.
    pub relays: Vec<String>,
    /// Cache scoped to this identity.
    pub store: DmMemoryStore,
    /// Recent authenticated rumor IDs retained per receiver for replay protection.
    /// Defaults to 4096. Values below one still retain the newest ID.
    pub replay_capacity: usize,
    /// Additional consent or receiver policy.
    pub authorize_send: Option<Box<DmAuthorizeSend>>,
}

impl Nip17DmAdapterOptions {
    /// Use the host relay tier and an empty account cache.
    pub fn new(owner_secret_key: SecretKey, relay_pool: Arc<dyn DmRelayPool>) -> Self {
        Self {
            owner_secret_key,
            relay_pool,
            relays: vec![],
            store: Default::default(),
            authorize_send: None,
            replay_capacity: 4096,
        }
    }
}

struct Inbox {
    owner: String,
    keys: Keys,
    store: DmMemoryStore,
}

impl Inbox {
    fn ingest(&self, wrap: &NostrEvent) -> Option<DmMessage> {
        if wrap.kind != 1059
            || !wrap
                .tags
                .iter()
                .any(|tag| matches!(tag.as_slice(), [name,key,..] if name=="p" && *key==self.owner))
        {
            return None;
        }
        let signed: Event = serde_json::from_value(json!(wrap)).ok()?;
        // rust-nostr verifies the envelope and kind 13 seal signatures,
        // matches rumor and seal authors, then validates the rumor ID.
        let rumor = UnwrappedGift::from_gift_wrap(&self.keys, &signed)
            .ok()?
            .rumor;
        if rumor.kind != Kind::PrivateDirectMessage {
            return None;
        }
        let id = rumor.id?.to_hex();
        let sender = rumor.pubkey.to_hex();
        let mut keys = vec![self.owner.clone(), sender.clone()];
        keys.extend(rumor.tags.public_keys().map(|key| key.to_hex()));
        let message = DmMessage {
            id,
            conversation_id: self.store.conversation_id_for(&keys),
            sender_pubkey: sender,
            created_at: rumor.created_at.as_secs(),
            content: rumor.content,
            status: DmMessageStatus::Received,
        };
        Some(self.store.upsert_message(message, &keys))
    }

    fn wrap(&self, recipient: PublicKey, content: &str, at: Timestamp) -> DmResult<NostrEvent> {
        // Match nostr-tools wrapManyEvents. Each gift contains a rumor with
        // only its own recipient, so it reveals no other destination.
        let mut rumor = UnsignedEvent::new(
            self.keys.public_key(),
            at,
            Kind::PrivateDirectMessage,
            [Tag::public_key(recipient)],
            content,
        );
        rumor.ensure_id();
        let gift = GiftWrapBuilder::new(recipient, rumor)
            .finalize(&self.keys)
            .map_err(|_| "send failed")?;
        wire(gift)
    }
}

/// A NIP-17 transport with NIP-59 verification, shared history and per-listener cancellation.
pub struct Nip17DmAdapter {
    inbox: Arc<Inbox>,
    pool: Arc<dyn DmRelayPool>,
    relays: Vec<String>,
    authorize_send: Option<Box<DmAuthorizeSend>>,
    history_loaded: bool,
    replay_capacity: usize,
    live: BTreeMap<String, DmDetach>,
}

/// Create an encrypted transport over a host-provided relay pool.
///
/// ```
/// use kehto_services::{DmRelayPool,DmService,Nip17DmAdapterOptions,create_nip17_dm_adapter,
///     create_dm_service,DmServiceOptions};
/// use std::sync::Arc;
/// fn messaging(key:nostr::key::SecretKey, relays:Arc<dyn DmRelayPool>)->DmService {
///     let adapter=create_nip17_dm_adapter(Nip17DmAdapterOptions::new(key,relays));
///     create_dm_service(DmServiceOptions::new(adapter))
/// }
/// ```
pub fn create_nip17_dm_adapter(options: Nip17DmAdapterOptions) -> Nip17DmAdapter {
    let keys = Keys::new(options.owner_secret_key);
    Nip17DmAdapter {
        inbox: Arc::new(Inbox {
            owner: keys.public_key().to_hex(),
            keys,
            store: options.store,
        }),
        pool: options.relay_pool,
        relays: options.relays,
        authorize_send: options.authorize_send,
        history_loaded: false,
        replay_capacity: options.replay_capacity.max(1),
        live: Default::default(),
    }
}

impl Nip17DmAdapter {
    fn filter(&self) -> Value {
        json!({"kinds":[1059],"#p":[self.inbox.owner]})
    }

    fn load_history(&mut self, relays: &[String], signal: &ApprovalSignal) -> DmResult<()> {
        check(signal)?;
        if !self.history_loaded {
            let mut filter = self.filter();
            filter["limit"] = 1000.into();
            let events = self.pool.query(&[filter], relays)?;
            check(signal)?;
            for event in events.iter().take(1000) {
                self.inbox.ingest(event);
            }
            self.history_loaded = true;
        }
        Ok(())
    }
}

impl DmAdapter for Nip17DmAdapter {
    fn status(&self) -> DmResult<DmStatus> {
        Ok(DmStatus::provider(
            "nip17",
            Some(self.inbox.owner.clone()),
            self.pool.is_available(),
            &[],
        ))
    }

    fn plan_relays(&self, operation: DmRelayOperation) -> Vec<String> {
        let filter = if operation == DmRelayOperation::Send {
            json!({"kinds":[1059]})
        } else {
            self.filter()
        };
        select(self.pool.as_ref(), &self.relays, &filter)
    }

    fn conversations_with_relays(
        &mut self,
        query: &DmConversationQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmConversationPage> {
        self.load_history(relays, signal)?;
        Ok(self.inbox.store.conversations(query))
    }

    fn messages_with_relays(
        &mut self,
        query: &DmMessageQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmMessagePage> {
        self.load_history(relays, signal)?;
        Ok(self.inbox.store.messages(query))
    }

    fn send_with_relays(
        &mut self,
        request: &DmSendRequest,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        check(signal)?;
        if !self.pool.is_available() {
            return Err("relay unavailable");
        }
        request.validate()?;
        if self
            .authorize_send
            .as_ref()
            .is_some_and(|allow| !allow(request))
        {
            return Err("forbidden");
        }
        // Kehto deduplicates recipients before calling wrapManyEvents, which
        // prepends a sender archive even for a note addressed to oneself.
        let recipients: IndexSet<_> = request.recipients.iter().cloned().collect();
        let keys: Vec<_> = std::iter::once(self.inbox.owner.clone())
            .chain(recipients)
            .collect();
        let timestamp = Timestamp::now();
        let wraps = keys
            .iter()
            .map(|key| {
                let recipient = PublicKey::from_hex(key).map_err(|_| "invalid recipient")?;
                self.inbox.wrap(recipient, &request.content, timestamp)
            })
            .collect::<DmResult<Vec<_>>>()?;
        for event in &wraps {
            check(signal)?;
            self.pool.publish(event, relays)?;
        }
        check(signal)?;
        let message = DmMessage {
            id: request
                .client_message_id
                .clone()
                .unwrap_or_else(|| wraps[0].id.clone()),
            conversation_id: request
                .conversation_id
                .clone()
                .unwrap_or_else(|| self.inbox.store.conversation_id_for(&keys)),
            sender_pubkey: self.inbox.owner.clone(),
            created_at: timestamp.as_secs(),
            content: request.content.clone(),
            status: DmMessageStatus::Sent,
        };
        Ok(DmSendResult {
            ok: true,
            message: self.inbox.store.upsert_message(message, &keys),
        })
    }

    fn subscribe_with_relays(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        check(signal)?;
        if !self.pool.is_available() {
            return Err("relay unavailable");
        }
        self.load_history(relays, signal)?;
        let inbox = self.inbox.clone();
        let gate = signal.clone();
        let request = request.clone();
        let replay_capacity = self.replay_capacity;
        let seen = Mutex::new(IndexSet::new());
        let callback = Arc::new(move |item| {
            if !gate.aborted()
                && let DmRelayItem::Event(event) = item
                && let Some(message) = inbox.ingest(&event)
                && request.accepts(&message)
            {
                let mut ids = seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !ids.insert(message.id.clone()) {
                    return;
                }
                if ids.len() > replay_capacity {
                    ids.shift_remove_index(0);
                }
                drop(ids);
                listener(message);
            }
        });
        let handle = self.pool.subscribe(&[self.filter()], callback, relays)?;
        check(signal)?;
        let gate = signal.clone();
        let subscription_id = super::next_id("nip17");
        self.live.insert(
            subscription_id.clone(),
            DmDetach::new(move || {
                gate.cancel();
                handle.unsubscribe();
            }),
        );
        Ok(DmSubscription { subscription_id })
    }

    fn unsubscribe(&mut self, id: &str) -> DmResult<DmOk> {
        Ok(DmOk {
            ok: self.live.remove(id).is_some(),
        })
    }

    fn close(&mut self) {
        self.live.clear();
    }
}
