use super::types::*;
use kehto_nip::NostrEvent;
use nostr::{
    event::{Event, EventBuilder, FinalizeEvent, Kind, Tag},
    key::Keys,
    types::Timestamp,
};
use serde_json::{Value, json};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// Nostr relay input. Only encrypted protocol events cross this boundary.
#[derive(Clone, Debug)]
pub enum DmRelayItem {
    /// A signed event received from a relay.
    Event(NostrEvent),
    /// End of stored events.
    Eose,
}

/// Relay callback. May run synchronously inside `subscribe`.
pub type DmRelayListener = Arc<dyn Fn(DmRelayItem) + Send + Sync>;
/// A physical unsubscribe operation. Drop also releases the handle.
pub struct DmDetach(Option<Box<dyn FnOnce() + Send>>);

impl DmDetach {
    /// Wrap a single host cancellation operation.
    pub fn new(detach: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(detach)))
    }
    /// Physically detach now.
    pub fn unsubscribe(self) {
        drop(self);
    }
}

impl Drop for DmDetach {
    fn drop(&mut self) {
        if let Some(detach) = self.0.take() {
            detach();
        }
    }
}

/// Share an existing host relay transport across encrypted adapters. Each filter
/// is a NIP-01 object. Enforce the supplied destinations even during retries.
pub trait DmRelayPool: Send + Sync {
    /// Install a live subscription and return its cancellation handle.
    fn subscribe(
        &self,
        filters: &[Value],
        callback: DmRelayListener,
        relay_urls: &[String],
    ) -> DmResult<DmDetach>;
    /// Publish an already signed event to exactly these destinations.
    fn publish(&self, event: &NostrEvent, relay_urls: &[String]) -> DmResult<()>;
    /// Optional history lookup. Hosts without query support start with empty history.
    fn query(&self, _filters: &[Value], _relay_urls: &[String]) -> DmResult<Vec<NostrEvent>> {
        Ok(vec![])
    }
    /// Resolve a routing tier, without contacting the network.
    fn select_relay_tier(&self, filters: &[Value]) -> Vec<String>;
    /// Current host transport health.
    fn is_available(&self) -> bool;
}

pub(super) fn wire(event: Event) -> DmResult<NostrEvent> {
    serde_json::from_value(json!(event)).map_err(|_| "invalid event")
}

pub(super) fn sign(
    keys: &Keys,
    kind: u16,
    created_at: u64,
    tags: Vec<Vec<String>>,
    content: String,
) -> DmResult<NostrEvent> {
    let tags = tags
        .into_iter()
        .map(Tag::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid event")?;
    let event = EventBuilder::new(Kind::from(kind), content)
        .custom_created_at(Timestamp::from_secs(created_at))
        .tags(tags)
        .finalize(keys)
        .map_err(|_| "signing failed")?;
    wire(event)
}

pub(super) fn select(pool: &dyn DmRelayPool, explicit: &[String], filter: &Value) -> Vec<String> {
    let urls = if explicit.is_empty() {
        pool.select_relay_tier(std::slice::from_ref(filter))
    } else {
        explicit.to_vec()
    };
    urls.into_iter()
        .collect::<indexmap::IndexSet<_>>()
        .into_iter()
        .collect()
}

// The relay may emit EOSE before subscribe returns. Always release the handle
// on EOSE, timeout or receiver shutdown, including synchronous setup.
pub(super) fn fetch(
    pool: &dyn DmRelayPool,
    filter: &Value,
    urls: &[String],
    timeout: Duration,
) -> DmResult<Vec<NostrEvent>> {
    let (tx, rx) = mpsc::channel();
    let _handle = pool.subscribe(
        std::slice::from_ref(filter),
        Arc::new(move |item| {
            let _ = tx.send(item);
        }),
        urls,
    )?;
    let start = Instant::now();
    let mut events = vec![];
    while let Ok(DmRelayItem::Event(event)) =
        rx.recv_timeout(timeout.saturating_sub(start.elapsed()))
    {
        events.push(event);
        if start.elapsed() >= timeout {
            break;
        }
    }
    Ok(events)
}
pub(super) fn subscribe_verified(
    pool: &dyn DmRelayPool,
    filter: &Value,
    urls: &[String],
    on_event: impl Fn(NostrEvent) + Send + Sync + 'static,
) -> DmResult<DmDetach> {
    let guard = kehto_runtime::ApprovalSignal::default();
    let active = guard.clone();
    let callback = Arc::new(move |item| {
        if !active.aborted()
            && let DmRelayItem::Event(event) = item
            && event.verify()
        {
            on_event(event);
        }
    });
    let handle = pool.subscribe(std::slice::from_ref(filter), callback, urls)?;
    Ok(DmDetach::new(move || {
        guard.cancel();
        handle.unsubscribe();
    }))
}
