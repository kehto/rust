use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Lowercase 32-byte public key, validated before a send reaches the adapter.
pub type DmHexPubkey = String;
/// Unix seconds.
pub type DmTimestamp = u64;
/// Public, payload-free wire error. Keep backend details in host diagnostics.
pub type DmError = &'static str;
/// Adapter operations return a normalized result or one public failure.
pub type DmResult<T> = Result<T, DmError>;

/// Current host availability and advisory labels.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmStatus {
    /// Whether this account can currently use the implementation.
    pub available: bool,
    /// Host user's public identity, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_pubkey: Option<DmHexPubkey>,
    /// Advisory labels, never negotiation inputs.
    pub implementations: Vec<String>,
    /// Available operations.
    pub capabilities: Vec<String>,
}

impl DmStatus {
    pub(super) fn provider(
        label: &str,
        owner: Option<String>,
        available: bool,
        extra: &[&str],
    ) -> Self {
        let capabilities = ["send", "receive", "subscribe", "history"]
            .into_iter()
            .chain(extra.iter().copied())
            .map(str::to_owned)
            .collect();
        Self {
            available,
            owner_pubkey: owner,
            implementations: vec![label.into()],
            capabilities,
        }
    }
}

/// Conversation visibility is determined by the runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DmConversationKind {
    /// A participant-addressed thread.
    Direct,
    /// A coordinator-backed group.
    Group,
}

/// Normalized delivery status.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DmMessageStatus {
    /// Accepted by the sending transport.
    Sent,
    /// Reported delivered.
    Delivered,
    /// Received from an authenticated transport.
    Received,
    /// Delivery failed.
    Failed,
}

/// An account visible in a conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmPeer {
    /// Account public key.
    pub pubkey: DmHexPubkey,
    /// Host-supplied display label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional avatar reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

/// A conversation summary without relay or ratchet state.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmConversation {
    /// Opaque thread identifier.
    pub id: String,
    /// Direct or group messaging.
    pub kind: DmConversationKind,
    /// Participants the host may reveal.
    pub participants: Vec<DmPeer>,
    /// Optional thread subject.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Number of unread items.
    pub unread: usize,
    /// Newest message timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DmTimestamp>,
}

/// Cleartext visible to the authorized applet. Never include a seal, session or key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmMessage {
    /// Stable message ID.
    pub id: String,
    /// Thread this message belongs to.
    pub conversation_id: String,
    /// Sender's public key.
    pub sender_pubkey: DmHexPubkey,
    /// Unix seconds.
    pub created_at: DmTimestamp,
    /// Decrypted text.
    pub content: String,
    /// Current delivery status.
    pub status: DmMessageStatus,
}

/// Cursor and page size for conversation history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmConversationQuery {
    /// Opaque continuation token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Requested maximum page size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Request a single conversation's history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmMessageQuery {
    /// Exact conversation identifier.
    pub conversation_id: String,
    /// Opaque continuation token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Requested maximum page size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// A page of conversation summaries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmConversationPage {
    /// Most recently updated first.
    pub conversations: Vec<DmConversation>,
    /// Next page, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// A page of normalized messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmMessagePage {
    /// Messages in chronological order.
    pub messages: Vec<DmMessage>,
    /// Next page, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// A new cleartext message for a host-selected encrypted transport.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmSendRequest {
    /// Use an existing conversation, or let the adapter derive one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// Intended recipients.
    pub recipients: Vec<DmHexPubkey>,
    /// Nonempty text.
    pub content: String,
    /// Client-side correlation identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_message_id: Option<String>,
}

impl DmSendRequest {
    pub(super) fn validate(&self) -> DmResult<()> {
        if self.recipients.is_empty()
            || self
                .recipients
                .iter()
                .any(|key| !super::super::lower_hex(key))
        {
            return Err("invalid recipient");
        }
        if self.content.is_empty() {
            return Err("content required");
        }
        Ok(())
    }
}

/// Successful encrypted send.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmSendResult {
    /// Transport accepted the message.
    pub ok: bool,
    /// Normalized local copy.
    pub message: DmMessage,
}

/// Live-delivery filter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmSubscribeRequest {
    /// Omit to receive all conversations visible to the requester.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
}

impl DmSubscribeRequest {
    pub(super) fn accepts(&self, message: &DmMessage) -> bool {
        self.conversation_id
            .as_deref()
            .is_none_or(|id| id == message.conversation_id)
    }
}

/// Live subscription handle scoped to one registered window.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmSubscription {
    /// Identifier to supply to `dm.unsubscribe`.
    pub subscription_id: String,
}

/// Unsubscribe result.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DmOk {
    /// Whether the subscription was active.
    pub ok: bool,
}

/// Approved operation class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmRelayOperation {
    /// Load conversations or history.
    History,
    /// Encrypt and publish.
    Send,
    /// Install a live receiver.
    Subscribe,
}

/// Authenticated, decrypted message callback.
pub type DmListener = Arc<dyn Fn(DmMessage) + Send + Sync>;

/// The private transport boundary. Implementations select destinations without
/// contacting relays and use only the URLs and signal supplied to execution.
/// An empty plan cannot run through a permissions-enabled service.
pub trait DmAdapter: Send {
    /// Current host account availability.
    fn status(&self) -> DmResult<DmStatus>;
    /// Select relay URLs without network or signing effects.
    fn plan_relays(&self, _operation: DmRelayOperation) -> Vec<String> {
        Vec::new()
    }
    /// Direct host conversation lookup.
    fn conversations(&mut self, query: &DmConversationQuery) -> DmResult<DmConversationPage> {
        self.conversations_with_relays(
            query,
            &self.plan_relays(DmRelayOperation::History),
            &ApprovalSignal::default(),
        )
    }
    /// Direct host history lookup.
    fn messages(&mut self, query: &DmMessageQuery) -> DmResult<DmMessagePage> {
        self.messages_with_relays(
            query,
            &self.plan_relays(DmRelayOperation::History),
            &ApprovalSignal::default(),
        )
    }
    /// Direct host send.
    fn send(&mut self, request: &DmSendRequest) -> DmResult<DmSendResult> {
        self.send_with_relays(
            request,
            &self.plan_relays(DmRelayOperation::Send),
            &ApprovalSignal::default(),
        )
    }
    /// Direct host subscription.
    fn subscribe(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
    ) -> DmResult<DmSubscription> {
        self.subscribe_with_relays(
            request,
            listener,
            &self.plan_relays(DmRelayOperation::Subscribe),
            &ApprovalSignal::default(),
        )
    }
    /// Return summaries with pre-authorized destinations.
    fn conversations_with_relays(
        &mut self,
        query: &DmConversationQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmConversationPage>;
    /// Return messages for one approved thread.
    fn messages_with_relays(
        &mut self,
        query: &DmMessageQuery,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmMessagePage>;
    /// Sign, encrypt and publish against the approved plan.
    fn send_with_relays(
        &mut self,
        request: &DmSendRequest,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSendResult>;
    /// Install a receiver against the approved plan.
    fn subscribe_with_relays(
        &mut self,
        request: &DmSubscribeRequest,
        listener: DmListener,
        relays: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription>;
    /// Stop one live receiver.
    fn unsubscribe(&mut self, subscription_id: &str) -> DmResult<DmOk>;
    /// End every active subscription and release transport resources.
    fn close(&mut self);
}
