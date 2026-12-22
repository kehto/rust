use super::transport::{fetch, select, sign, subscribe_verified};
use super::{DmDetach, DmRelayPool, DmResult};
use kehto_nip::NostrEvent;
use nostr::{
    key::{Keys, SecretKey},
    types::Timestamp,
};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Host relay options for a Double Ratchet implementation.
pub struct NdrRelayTransportOptions {
    /// Shared encrypted-event transport.
    pub relay_pool: Arc<dyn DmRelayPool>,
    /// Optional device key for unsigned NDR events only.
    pub publish_secret_key: Option<SecretKey>,
    /// Explicit relay URLs or an empty list to select the host tier.
    pub relays: Vec<String>,
    /// Maximum wait for stored events.
    pub fetch_timeout: Duration,
}

impl NdrRelayTransportOptions {
    /// Start with a 500 ms fetch timeout and signed publications only.
    pub fn new(relay_pool: Arc<dyn DmRelayPool>) -> Self {
        Self {
            relay_pool,
            publish_secret_key: None,
            relays: vec![],
            fetch_timeout: Duration::from_millis(500),
        }
    }
}

/// A host-created NDR payload that still needs a device signature.
#[derive(Default)]
pub struct NdrUnsignedEvent {
    /// Defaults to kind 1060.
    pub kind: Option<u16>,
    /// Defaults to the current time.
    pub created_at: Option<u64>,
    /// NIP-01 tags.
    pub tags: Vec<Vec<String>>,
    /// Already encrypted by the host Double Ratchet runtime.
    pub content: String,
}

/// Signed or host-authored NDR publication.
pub enum NdrPublishEvent {
    /// Verify and publish without re-signing.
    Signed(NostrEvent),
    /// Sign locally using the configured device.
    Unsigned(NdrUnsignedEvent),
}

/// Host-side Nostr transport passed to a Double Ratchet runtime.
pub struct NdrRelayTransport {
    pool: Arc<dyn DmRelayPool>,
    keys: Option<Keys>,
    relays: Vec<String>,
    timeout: Duration,
}

/// Connect NDR's relay operations to an existing Kehto DM pool.
/// Only the encrypted outer event enters this transport.
pub fn create_ndr_relay_transport(options: NdrRelayTransportOptions) -> NdrRelayTransport {
    NdrRelayTransport {
        pool: options.relay_pool,
        keys: options.publish_secret_key.map(Keys::new),
        relays: options.relays,
        timeout: options.fetch_timeout,
    }
}

impl NdrRelayTransport {
    /// Forward verified events until cancellation. EOSE is internal to the relay.
    pub fn nostr_subscribe(
        &self,
        filter: &Value,
        on_event: impl Fn(NostrEvent) + Send + Sync + 'static,
    ) -> DmResult<DmDetach> {
        let urls = select(self.pool.as_ref(), &self.relays, filter);
        subscribe_verified(self.pool.as_ref(), filter, &urls, on_event)
    }

    /// Collect verified stored events until EOSE or the configured timeout.
    pub fn nostr_fetch(&self, filter: &Value) -> DmResult<Vec<NostrEvent>> {
        let urls = select(self.pool.as_ref(), &self.relays, filter);
        let mut events = fetch(self.pool.as_ref(), filter, &urls, self.timeout)?;
        events.retain(NostrEvent::verify);
        Ok(events)
    }

    /// Publish once to the configured relay set. Reject signature failures.
    pub fn nostr_publish(&self, event: NdrPublishEvent) -> DmResult<NostrEvent> {
        let event = match event {
            NdrPublishEvent::Signed(event) if event.verify() => event,
            NdrPublishEvent::Signed(_) => return Err("invalid event"),
            NdrPublishEvent::Unsigned(event) => {
                let keys = self
                    .keys
                    .as_ref()
                    .ok_or("publishSecretKey required for unsigned NDR events")?;
                sign(
                    keys,
                    event.kind.unwrap_or(1060),
                    event
                        .created_at
                        .unwrap_or_else(|| Timestamp::now().as_secs()),
                    event.tags,
                    event.content,
                )?
            }
        };
        let urls = select(
            self.pool.as_ref(),
            &self.relays,
            &json!({"kinds":[event.kind]}),
        );
        self.pool.publish(&event, &urls)?;
        Ok(event)
    }
}
