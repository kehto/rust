use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::RING_BUFFER_SIZE;

/// A raw pool delivery. The runtime supplies the original subscription ID.
#[derive(Clone, Debug, PartialEq)]
pub enum RelayItem {
    /// An authenticated Nostr event.
    Event(Value),
    /// Stored events exhausted. Live subscriptions remain open.
    Eose,
    /// Transport ended, with a reason safe to disclose to the caller.
    Closed(String),
}

/// Callback retained by an asynchronous pool until the subscription ends.
///
/// `false` means the runtime retired the reader or its bounded queue filled.
/// Stop producing messages for this registration.
pub type RelayReceiver = Box<dyn Fn(RelayItem) -> bool + Send + Sync>;

/// A cleanup callback owned by one subscription. Runs once on drop or explicit close.
pub struct RelaySubscriptionHandle(Option<Box<dyn FnOnce() + Send>>);

impl RelaySubscriptionHandle {
    /// Bind an adapter's unsubscribe operation to a registration lifetime.
    pub fn new(unsubscribe: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(unsubscribe)))
    }

    /// Stop the underlying subscription now.
    pub fn unsubscribe(self) {
        drop(self);
    }
}

impl Drop for RelaySubscriptionHandle {
    fn drop(&mut self) {
        // A failed cleanup must not prevent retirement of sibling subscriptions.
        let _ = self.0.take().map(super::failure::service_call);
    }
}

/// A host relay transport. Execution receives only the approved destination snapshot.
///
/// Source selection must be free of network effects. The adapter verifies incoming
/// events and applies its destination policy, including DNS and private-network
/// checks, before opening a connection.
pub trait RelayPoolAdapter: Send {
    /// Whether this pool can currently accept work.
    fn is_available(&self) -> bool;

    /// Choose unhinted destinations. A scoped subscription bypasses this selector.
    fn select_relay_tier(&mut self, filters: &[Value]) -> Vec<String>;

    /// Subscribe to exactly these approved URLs. The callback may outlive this call.
    fn subscribe_to_relays(
        &mut self,
        relay_urls: &[String],
        filters: &[Value],
        receive: RelayReceiver,
    ) -> Result<RelaySubscriptionHandle, String>;

    /// Return success only when the signed publish has been accepted.
    fn publish_to_relays(&mut self, relay_urls: &[String], event: &Value) -> Result<(), String>;
}

/// Optional cache for adapter-backed reads. Only authenticated raw events belong here.
pub trait CacheAdapter: Send {
    /// Whether cache access is currently possible.
    fn is_available(&self) -> bool;
    /// Read cached events. A failure falls back to the transport.
    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String>;
    /// Best-effort write of the original event, before any decryption.
    fn store(&mut self, event: &Value);
}

/// Encryption scheme selected by the sender. Omission selects NIP-44.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayEncryption {
    /// NIP-44.
    Nip44,
    /// Explicit NIP-04 selection.
    Nip04,
}

impl RelayEncryption {
    /// Canonical wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nip44 => "nip44",
            Self::Nip04 => "nip04",
        }
    }
}

/// A host-managed signing provider. Private key material never enters the envelope.
///
/// The host chooses the active account and can inspect a template before signing.
/// The runtime treats provider errors as private and returns bounded failures.
pub trait RelaySigner: Send {
    /// Sign a template for an authenticated caller. Return the complete signed event.
    fn sign_event(&mut self, window_id: &str, template: &Value) -> Result<Value, String>;

    /// Whether this account can use the requested encryption scheme.
    fn can_encrypt(&self, _window_id: &str, _scheme: RelayEncryption) -> bool {
        false
    }

    /// Encrypt content before signing. Failure never falls back to plaintext.
    fn encrypt(
        &mut self,
        _window_id: &str,
        _recipient: &str,
        _scheme: RelayEncryption,
        _plaintext: &str,
    ) -> Result<String, String> {
        Err("encryption unavailable".into())
    }

    /// Return plaintext for an encrypted delivery, or reject it.
    ///
    /// The caller identifies encrypted events with [`RelayOptions::is_encrypted`].
    /// The provider must verify the sender and recipient before decryption.
    fn decrypt(&mut self, _window_id: &str, _event: &Value) -> Result<String, String> {
        Err("decryption unavailable".into())
    }
}

/// Live host settings sampled at each signed publication or local insertion.
/// Leave a field unset to use its original [`RelayOptions`] value. These settings
/// do not change destination approval, transport queues or query limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeConfigOverrides {
    /// Oldest acceptable event age and retention window for committed IDs.
    /// In-flight publications remain reserved until completion or cancellation.
    pub replay_window_seconds: Option<u64>,
    /// How many local events to retain. Zero disables replay, preserving live delivery.
    pub ring_buffer_size: Option<usize>,
}

/// Read live, trusted host settings. Keep this callback local and nonblocking.
pub type RuntimeConfigProvider = Box<dyn FnMut() -> RuntimeConfigOverrides + Send>;

/// Options for [`super::RelayHandler`]. Network, cache, signing and sidecar resource
/// access are absent until the host supplies them.
pub struct RelayOptions {
    /// Used when no registered relay service owns the operation.
    pub relay_pool: Option<Box<dyn RelayPoolAdapter>>,
    /// Optional local cache used with the fallback pool.
    pub cache: Option<Box<dyn CacheAdapter>>,
    /// Signing and encryption provider selected by the host.
    pub signer: Option<Box<dyn RelaySigner>>,
    /// Recognize encrypted deliveries. The default protects NIP-04 and gift wraps.
    /// Hosts must classify any additional NIP-44 event conventions they support.
    pub is_encrypted: Box<dyn Fn(&Value) -> bool + Send>,
    /// Return true only for authorized, already verified NAP-RESOURCE entries.
    /// Default off. This hook never initiates a fetch.
    pub allow_resource: Option<RelayResourcePolicy>,
    /// Seconds since the Unix epoch, used by replay, injection and the 15 second EOSE deadline.
    pub now: Box<dyn Fn() -> u64 + Send>,
    /// Generate 16 bytes for a local injected event ID or a temporary query ID.
    pub random_id: Box<dyn FnMut() -> Option<[u8; 16]> + Send>,
    /// Maximum number of adapter or shell events kept for local replay.
    pub ring_buffer_size: usize,
    /// Replay reservation age in seconds for signed publishes.
    pub replay_window_seconds: u64,
    /// Maximum pending adapter notifications per reader, including synchronous bursts.
    pub queue_capacity: usize,
    /// Number of recent event IDs remembered per live subscription. Default 4096.
    /// After eviction, an ID may be delivered again. Zero disables deduplication
    /// on live subscriptions. Queries deduplicate over their entire lifetime.
    pub max_recent_event_ids: usize,
    /// Limit on unique results in one query. Default 4096. Unlike the web
    /// implementation, an oversized query fails with `relay query limit exceeded`
    /// and releases its reader without returning a partial result set.
    pub max_query_events: usize,
    /// Receives rate-limited warnings with no request data.
    pub warn: Box<dyn FnMut(&'static str) + Send>,
}

/// Host gate for a pre-resolved NAP-RESOURCE record on a verified window.
pub type RelayResourcePolicy = Box<dyn Fn(&str, &Value) -> bool + Send>;

impl Default for RelayOptions {
    fn default() -> Self {
        Self {
            relay_pool: None,
            cache: None,
            signer: None,
            is_encrypted: Box::new(|event| matches!(event["kind"].as_u64(), Some(4 | 1059))),
            allow_resource: None,
            now: Box::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            }),
            random_id: Box::new(|| {
                let mut id = [0; 16];
                getrandom::fill(&mut id).ok().map(|()| id)
            }),
            ring_buffer_size: RING_BUFFER_SIZE,
            replay_window_seconds: 30,
            queue_capacity: 4096,
            max_recent_event_ids: 4096,
            max_query_events: 4096,
            warn: Box::new(|message| eprintln!("{message}")),
        }
    }
}
