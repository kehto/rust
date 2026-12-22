use super::super::lower_hex;
use super::service::check;
use super::*;
use kehto_runtime::ApprovalSignal;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// A Cordn client that already presents the normalized DM contract.
pub use super::types::DmAdapter as CordnDmClient;

/// Group protection provided by the host. A coordinator record only carries
/// base64 bytes. Authenticate the sender and group on decode. NAP-DM forbids
/// exposing application plaintext as the relay payload.
pub trait CordnMessageCodec: Send + Sync {
    /// Encrypt and authenticate a request for the selected group.
    fn encode_message(
        &self,
        request: &DmSendRequest,
        gid: &str,
        owner: &str,
    ) -> DmResult<CordnCodecResult>;
    /// Verify membership and authenticity before returning cleartext.
    fn decode_message(&self, record: &CordnGroupMessage, owner: &str) -> DmResult<DmMessage>;
}

/// Choose a normalized client or a coordinator plus an authenticated codec.
#[derive(Default)]
pub struct CordnDmAdapterOptions {
    /// An existing encrypted client.
    pub client: Option<Box<dyn CordnDmClient>>,
    /// A group record coordinator used with the codec.
    pub coordinator: Option<Box<dyn CordnCoordinatorClient>>,
    /// Required for coordinator mode. A normalized client may supply this in status.
    pub owner_pubkey: Option<String>,
    /// Group used when a request omits a conversation identifier.
    pub default_group_id: Option<String>,
    /// Account-local history cache for coordinator mode.
    pub store: DmMemoryStore,
    /// Host-defined group encryption. There is no plaintext fallback.
    pub codec: Option<Arc<dyn CordnMessageCodec>>,
}

#[derive(Clone)]
struct GroupInbox {
    owner: String,
    codec: Arc<dyn CordnMessageCodec>,
    store: DmMemoryStore,
}

impl GroupInbox {
    fn decode(&self, gid: &str, record: &CordnGroupMessage) -> DmResult<DmMessage> {
        if record.gid != gid {
            return Err("invalid message");
        }
        let message = self.codec.decode_message(record, &self.owner)?;
        if !lower_hex(&message.sender_pubkey)
            || message.conversation_id != format!("group:{gid}")
            || message.id.is_empty()
        {
            return Err("invalid message");
        }
        Ok(message)
    }

    fn save(&self, message: DmMessage) -> DmMessage {
        let peers = [self.owner.clone(), message.sender_pubkey.clone()];
        self.store.upsert_message(message, &peers)
    }
}

struct Groups {
    client: Box<dyn CordnCoordinatorClient>,
    inbox: GroupInbox,
    default_id: Option<String>,
    live: BTreeMap<String, CordnCoordinatorSubscription>,
}

enum Backend {
    Client(Box<dyn CordnDmClient>, Option<String>),
    Coordinator(Groups),
}

/// A normalized Cordn implementation with optional group coordination.
pub struct CordnDmAdapter {
    backend: Backend,
    closed: bool,
}

/// Wrap one existing client, or connect a coordinator to the host's group
/// encryption implementation. Unauthenticated base64 plaintext is unsupported.
///
/// ```
/// use kehto_services::{CordnDmAdapterOptions,create_cordn_dm_adapter,CordnDmClient};
/// fn install(client:Box<dyn CordnDmClient>)->kehto_services::DmResult<kehto_services::CordnDmAdapter>{
///     create_cordn_dm_adapter(CordnDmAdapterOptions{client:Some(client),..Default::default()})
/// }
/// ```
pub fn create_cordn_dm_adapter(options: CordnDmAdapterOptions) -> DmResult<CordnDmAdapter> {
    let backend = match (options.client, options.coordinator) {
        (Some(client), None) => Backend::Client(client, options.owner_pubkey),
        (None, Some(client)) => Backend::Coordinator(Groups {
            client,
            inbox: GroupInbox {
                owner: options
                    .owner_pubkey
                    .filter(|s| lower_hex(s))
                    .ok_or("not signed in")?,
                codec: options.codec.ok_or("encrypted group codec required")?,
                store: options.store,
            },
            default_id: options.default_group_id,
            live: Default::default(),
        }),
        _ => return Err("exactly one client or coordinator is required"),
    };
    Ok(CordnDmAdapter {
        backend,
        closed: false,
    })
}

fn group_id(input: Option<&str>) -> DmResult<&str> {
    input
        .map(|id| id.strip_prefix("group:").unwrap_or(id))
        .filter(|id| !id.is_empty())
        .ok_or("group id required")
}

impl Groups {
    fn fetch(
        &mut self,
        gid: &str,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<Vec<CordnGroupMessage>> {
        let mut rows = self.client.fetch_group_messages(gid, 0, relays, signal)?;
        check(signal)?;
        rows.sort_by_key(|row| row.cursor);
        Ok(rows)
    }

    fn send(
        &mut self,
        request: &DmSendRequest,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        let gid = group_id(
            request
                .conversation_id
                .as_deref()
                .or(self.default_id.as_deref())
                .or_else(|| request.recipients.first().map(String::as_str)),
        )?;
        let encoded = self
            .inbox
            .codec
            .encode_message(request, gid, &self.inbox.owner)?;
        if encoded.gid != gid {
            return Err("invalid message");
        }
        check(signal)?;
        let record = self.client.post_group_message(&encoded, relays, signal)?;
        check(signal)?;
        if record.msg_64 != encoded.msg_64 {
            return Err("invalid message");
        }
        let mut message = self.inbox.decode(gid, &record)?;
        if message.sender_pubkey != self.inbox.owner {
            return Err("invalid message");
        }
        message.status = DmMessageStatus::Sent;
        Ok(DmSendResult {
            ok: true,
            message: self.inbox.save(message),
        })
    }

    fn subscribe(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        let gid = group_id(
            request
                .conversation_id
                .as_deref()
                .or(self.default_id.as_deref()),
        )?
        .to_owned();
        let mut after = 0;
        for record in self.fetch(&gid, relays, signal)? {
            let Ok(message) = self.inbox.decode(&gid, &record) else {
                continue;
            };
            if record.cursor > after {
                after = record.cursor;
                listener(self.inbox.save(message));
            }
        }
        check(signal)?;
        let inbox = self.inbox.clone();
        let group = gid.clone();
        let gate = signal.clone();
        let last = AtomicU64::new(after);
        let callback = Arc::new(move |record: CordnGroupMessage| {
            if !gate.aborted()
                && record.cursor > last.load(Ordering::Acquire)
                && let Ok(message) = inbox.decode(&group, &record)
                && last.fetch_max(record.cursor, Ordering::AcqRel) < record.cursor
            {
                listener(inbox.save(message));
            }
        });
        let handle = self
            .client
            .subscribe_group_messages(&gid, after, callback, relays, signal)?;
        check(signal)?;
        let gate = signal.clone();
        let subscription_id = super::next_id("cordn");
        self.live.insert(
            subscription_id.clone(),
            DmDetach::new(move || {
                gate.cancel();
                handle.unsubscribe();
            }),
        );
        Ok(DmSubscription { subscription_id })
    }
}

impl CordnDmAdapter {
    fn active(&self, signal: &ApprovalSignal) -> DmResult<()> {
        if self.closed {
            return Err("unavailable");
        }
        check(signal)
    }
}

impl DmAdapter for CordnDmAdapter {
    fn status(&self) -> DmResult<DmStatus> {
        let (owner, extra) = match &self.backend {
            Backend::Client(client, owner) => (owner.clone(), Some(client.status()?)),
            Backend::Coordinator(group) => (Some(group.inbox.owner.clone()), None),
        };
        let mut result = DmStatus::provider("cordn", owner, !self.closed, &["contextvm"]);
        if let Some(extra) = extra {
            result.available &= extra.available;
            result.owner_pubkey = extra.owner_pubkey.or(result.owner_pubkey);
            result.implementations.extend(extra.implementations);
            result.capabilities.extend(extra.capabilities);
        }
        Ok(result)
    }

    fn plan_relays(&self, op: DmRelayOperation) -> Vec<String> {
        match &self.backend {
            Backend::Client(client, _) => client.plan_relays(op),
            Backend::Coordinator(group) => group.client.plan_relays(op),
        }
    }

    fn conversations_with_relays(
        &mut self,
        query: &DmConversationQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmConversationPage> {
        self.active(signal)?;
        match &mut self.backend {
            Backend::Client(client, _) => client.conversations_with_relays(query, relays, signal),
            Backend::Coordinator(group) => Ok(group.inbox.store.conversations(query)),
        }
    }

    fn messages_with_relays(
        &mut self,
        query: &DmMessageQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmMessagePage> {
        self.active(signal)?;
        match &mut self.backend {
            Backend::Client(client, _) => client.messages_with_relays(query, relays, signal),
            Backend::Coordinator(group) => {
                let gid = group_id(Some(&query.conversation_id))?;
                for record in group.fetch(gid, relays, signal)? {
                    if let Ok(message) = group.inbox.decode(gid, &record) {
                        group.inbox.save(message);
                    }
                }
                let normalized = DmMessageQuery {
                    conversation_id: format!("group:{gid}"),
                    ..query.clone()
                };
                Ok(group.inbox.store.messages(&normalized))
            }
        }
    }

    fn send_with_relays(
        &mut self,
        request: &DmSendRequest,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        self.active(signal)?;
        request.validate()?;
        match &mut self.backend {
            Backend::Client(client, _) => client.send_with_relays(request, relays, signal),
            Backend::Coordinator(group) => group.send(request, relays, signal),
        }
    }

    fn subscribe_with_relays(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        self.active(signal)?;
        match &mut self.backend {
            Backend::Client(client, _) => {
                client.subscribe_with_relays(request, listener, relays, signal)
            }
            Backend::Coordinator(group) => group.subscribe(request, listener, relays, signal),
        }
    }

    fn unsubscribe(&mut self, id: &str) -> DmResult<DmOk> {
        match &mut self.backend {
            Backend::Client(client, _) => client.unsubscribe(id),
            Backend::Coordinator(group) => Ok(DmOk {
                ok: group.live.remove(id).is_some(),
            }),
        }
    }

    fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            match &mut self.backend {
                Backend::Client(client, _) => client.close(),
                Backend::Coordinator(group) => {
                    group.live.clear();
                    group.client.close();
                }
            }
        }
    }
}

impl Drop for CordnDmAdapter {
    fn drop(&mut self) {
        self.close();
    }
}
