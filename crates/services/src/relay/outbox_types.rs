//! Outbox routing contracts. Host-only plan fields never cross the wire.

use super::{RelayCallback, RelayReply};
use kehto_runtime::{ApprovalSignal, RelaySubscriptionHandle};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// NIP-65 relay metadata for one author.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelayListEntry {
    /// Where this author reads, used for inbox delivery.
    pub read: Vec<String>,
    /// Where this author publishes, used to read their events.
    pub write: Vec<String>,
}

impl RelayListEntry {
    /// Build a router entry from a verified kind-10002 event's parsed tags.
    /// See [`kehto_nip::parse_nip65_relay_list`].
    pub fn from_nip65(entries: &[kehto_nip::RelayEntry]) -> Self {
        Self {
            read: kehto_nip::select_read_relays(entries),
            write: kehto_nip::select_write_relays(entries),
        }
    }
}

/// Which NIP-65 list entries are relevant to the caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutboxDirection {
    /// Read events from the authors' write relays.
    #[default]
    Read,
    /// Write to the authors' read relays.
    Write,
}

/// A filter-independent request for relay discovery.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutboxTarget {
    /// One or more NIP-65 owners to look up.
    pub authors: Vec<String>,
    /// A single owner, used when `authors` is empty.
    pub pubkey: Option<String>,
    /// Read is the default.
    pub direction: OutboxDirection,
}

/// Source reported to an applet by `outbox.resolveRelays`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OutboxRelaySource {
    /// Author NIP-65 relay lists.
    Nip65,
    /// Host metadata cache.
    Cache,
    /// Host-selected destinations.
    #[default]
    Policy,
    /// Host fallback tier.
    Fallback,
}

/// Reason an individual relay was included in a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxRelayOrigin {
    /// Selected by a NIP-65 owner.
    Nip65,
    /// Explicit caller hint admitted by host policy.
    Hint,
    /// Host-provided fallback URL.
    Fallback,
}

/// Destination snapshot. Approval binds all required targets and the signing identity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxRelayPlan {
    /// Exact permitted destinations, in resolution order.
    pub relays: Vec<String>,
    /// How the shell chose this relay set.
    pub source: OutboxRelaySource,
    /// Requested authors with unavailable relay lists.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_authors: Vec<String>,
    /// Host-only identity resolved before a publish is approved.
    #[serde(skip)]
    pub author: Option<String>,
    /// Host-only own and inbox relays that must all accept a publish.
    #[serde(skip)]
    pub required_relays: Vec<String>,
    /// Host-only marker when planning could not cover every author.
    #[serde(skip)]
    pub partial: bool,
    /// Per-relay provenance for host transports, omitted from wire results.
    #[serde(skip)]
    pub routing: BTreeMap<String, (OutboxRelayOrigin, Vec<String>)>,
}

/// Options for a single verified event lookup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutboxEventOptions {
    /// Optional author whose write relays should be used.
    pub author: Option<String>,
    /// Caller-supplied candidates, filtered by host policy.
    pub relays: Vec<String>,
    /// Wall-clock budget in milliseconds.
    pub timeout_ms: Option<u64>,
}

impl OutboxEventOptions {
    pub(super) fn query(&self, id: &str) -> (Value, OutboxQueryOptions) {
        let mut filter = json!({"ids":[id]});
        let authors: Vec<_> = self
            .author
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect();
        if !authors.is_empty() {
            filter["authors"] = json!(authors);
        }
        (
            filter,
            OutboxQueryOptions {
                authors,
                relays: self.relays.clone(),
                timeout_ms: self.timeout_ms,
                limit: Some(1),
            },
        )
    }
}

/// Options for bounded queries and live subscriptions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutboxQueryOptions {
    /// Explicit owners in addition to the authors in the filters.
    pub authors: Vec<String>,
    /// Suggested relay URLs subject to host policy and approval.
    pub relays: Vec<String>,
    /// Maximum most-recent events in the aggregate or initial backfill.
    pub limit: Option<usize>,
    /// Overall deadline for a query, or initial backfill window for a live read.
    pub timeout_ms: Option<u64>,
}

/// Options for `outbox.subscribe`.
pub type OutboxSubscribeOptions = OutboxQueryOptions;

/// The author and recipient relays are required. Explicit URL candidates are best effort.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxPublishOptions {
    /// Caller-supplied relay candidates.
    pub relays: Vec<String>,
    /// Include the signing identity's write relays. Defaults to true.
    pub to_outbox: bool,
    /// Every policy-allowed read relay for each requested recipient is required.
    pub to_inboxes: Vec<String>,
}

impl Default for OutboxPublishOptions {
    fn default() -> Self {
        Self {
            relays: Vec::new(),
            to_outbox: true,
            to_inboxes: Vec::new(),
        }
    }
}

/// Aggregate of a bounded outbox query.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OutboxResult {
    /// Verified NAP-RELAY event results, deduplicated by ID.
    pub events: Vec<Value>,
    /// True if discovery, approval budgeting or relay failures limited the result.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// An error reason when the query failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl OutboxResult {
    pub(super) fn failure(reason: &str, incomplete: bool) -> Self {
        Self {
            events: Vec::new(),
            incomplete,
            error: Some(reason.into()),
        }
    }

    pub(super) fn event(self, id: &str) -> OutboxEventResult {
        let result = self.events.into_iter().find(|r| r["event"]["id"] == id);
        let error = self
            .error
            .or_else(|| result.is_none().then(|| "not found".into()));
        OutboxEventResult {
            result,
            error,
            incomplete: self.incomplete,
        }
    }
}

/// One verified event lookup, preserving any partial-read marker.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OutboxEventResult {
    /// Matching NAP-RELAY result, omitted if not found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// True if the search was partial.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// Reason for a failed lookup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One signature and the results from the approved publish fanout.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxPublishResult {
    /// Whether all required relays accepted the event.
    pub ok: bool,
    /// Host-signed event, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<Value>,
    /// Signed event identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Outcome of publishing to each planned URL.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub relays: BTreeMap<String, bool>,
    /// Public reason for failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl OutboxPublishResult {
    pub(super) fn failure(error: &str) -> Self {
        Self {
            error: Some(error.into()),
            ..Default::default()
        }
    }
}

/// Relay transport used by the concrete NIP-65 router.
///
/// Use a boxed [`super::RelayPoolServiceOptions`] to reuse a transport that
/// accepts explicit destinations and reports success for the whole batch.
/// Implement this trait directly for per-relay status or author routing metadata.
pub trait OutboxRelayPool: Send {
    /// Open exactly these URLs on behalf of these routing authors. Return promptly.
    fn subscribe(
        &mut self,
        filters: &[Value],
        relay_urls: &[String],
        callback: RelayCallback,
        origin: OutboxRelayOrigin,
        authors: &[String],
    ) -> Result<RelaySubscriptionHandle, String>;

    /// Publish once to the complete set. Return `None` if every relay accepted it.
    fn publish(
        &mut self,
        event: &Value,
        relay_urls: &[String],
    ) -> Result<Option<BTreeMap<String, bool>>, String>;

    /// Whether this transport can currently accept work.
    fn is_available(&self) -> bool;
}

impl OutboxRelayPool for Box<dyn super::RelayPoolServiceOptions> {
    fn subscribe(
        &mut self,
        filters: &[Value],
        relay_urls: &[String],
        callback: RelayCallback,
        origin: OutboxRelayOrigin,
        _authors: &[String],
    ) -> Result<RelaySubscriptionHandle, String> {
        self.as_mut().subscribe(
            filters,
            callback,
            relay_urls,
            origin == OutboxRelayOrigin::Hint,
        )
    }

    fn publish(
        &mut self,
        event: &Value,
        relay_urls: &[String],
    ) -> Result<Option<BTreeMap<String, bool>>, String> {
        self.as_mut().publish_to_relays(relay_urls, event)?;
        Ok(None)
    }

    fn is_available(&self) -> bool {
        self.as_ref().is_available()
    }
}

/// Synchronous lookup of NIP-65 lists from a host-owned index.
pub type RelayListLoader =
    Box<dyn FnMut(&[String]) -> Result<BTreeMap<String, RelayListEntry>, String> + Send>;

/// Complete a deferred read of a NIP-65 index from a host task or worker.
pub type RelayListReply = RelayReply<Result<BTreeMap<String, RelayListEntry>, String>>;

/// Optional host-owned background read. Return promptly and complete the
/// supplied reply when the lists are available. An error uses the fallback tier.
/// The lookup precedes approval, so use an existing host index without contacting
/// any applet-selected destinations.
pub type RelayListLoaderAsync = Arc<dyn Fn(&[String], RelayListReply) + Send + Sync>;

/// Poll a pending relay plan without opening a subscription. Drop it to cancel.
pub type OutboxReadPlanPoller = Box<dyn FnMut() -> Option<Result<OutboxRelayPlan, String>> + Send>;

/// Host signer. Before returning, check that the user approved this template.
pub type OutboxSigner = Box<dyn FnMut(&Value) -> Result<Value, String> + Send>;

/// Signature verification. The default checks NIP-01 IDs and signatures using [`kehto_nip::NostrEvent::verify`].
pub type OutboxVerifier = Arc<dyn Fn(&Value) -> bool + Send + Sync>;

/// Apply a host-specific policy after the URL passes syntax validation.
pub type OutboxRelayPolicy = Box<dyn Fn(&str) -> bool + Send>;

/// A bounded read that exposes new results while aggregating until EOSE or a deadline.
pub trait OutboxQueryStream: Send {
    /// Deliver unique verified arrivals, then yield the aggregate when complete.
    fn poll(&mut self, sink: &mut OutboxQueryStreamSink<'_>) -> Option<OutboxResult>;

    /// Release transport handles and settle with the partial result. Idempotent.
    fn close(&mut self) -> OutboxResult;
}

/// Receives one signed event with sidecar metadata as it becomes available.
pub type OutboxQueryStreamSink<'a> = dyn FnMut(Value) + 'a;

/// Live subscription sink. NAP-OUTBOX has no EOSE wire message.
pub trait OutboxSubscriptionSink {
    /// Accept one verified NAP-RELAY result.
    fn event(&mut self, result: Value);
    /// Retire the subscription, optionally giving a safe-to-disclose reason.
    fn closed(&mut self, reason: Option<&str>);
}

/// A live stream which the host polls on its own event loop.
pub trait OutboxRouterSubscription: Send {
    /// Deliver ready events or an upstream close to the sink.
    fn poll(&mut self, sink: &mut dyn OutboxSubscriptionSink);
    /// Close all transport handles once.
    fn close(&mut self);
}

/// Planning is separate from effects so the shell can approve exact destinations.
pub trait OutboxRouter: Send {
    /// Set the host notification hook used by independent provider queues.
    /// Hosts using an external executor can leave this method empty.
    fn set_delivery_waker(&mut self, _wake: Option<kehto_runtime::DeliveryWaker>) {}
    /// Resolve a diagnostic read/write plan.
    fn resolve_relays(&mut self, target: &OutboxTarget) -> Result<OutboxRelayPlan, String>;

    /// Choose read destinations without opening any subscription.
    fn plan_read(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Result<OutboxRelayPlan, String>;

    /// Delay read planning when the host needs time to resolve a NIP-65 index.
    /// A scoped service approves the eventual snapshot before it opens any relays.
    fn plan_read_async(
        &mut self,
        _filters: &[Value],
        _options: &OutboxQueryOptions,
    ) -> Option<OutboxReadPlanPoller> {
        None
    }

    /// Query only a fixed set of destinations, without rediscovery.
    fn query_with_plan(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxQueryStream>, String>;

    /// Stream over the exact approved destinations.
    fn subscribe_with_plan(
        &mut self,
        filters: &[Value],
        options: &OutboxSubscribeOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxRouterSubscription>, String>;

    /// Plan signing identity and fanout before requesting a signature.
    fn plan_publish(&mut self, options: &OutboxPublishOptions) -> Result<OutboxRelayPlan, String>;

    /// Sign once and execute only the given plan. Recheck cancellation after signing.
    fn publish_with_plan(
        &mut self,
        template: &Value,
        plan: &OutboxRelayPlan,
        signal: &ApprovalSignal,
    ) -> Result<OutboxPublishResult, String>;

    /// Query for trusted host code. Drive the stream from a worker if waiting would block the UI.
    fn query(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Result<OutboxResult, String> {
        let mut stream = self.query_stream(filters, options)?;
        loop {
            if let Some(result) = stream.poll(&mut |_| {}) {
                return Ok(result);
            }
            std::thread::park_timeout(std::time::Duration::from_millis(1));
        }
    }

    /// Read exactly one event ID for a trusted host.
    fn get_event(
        &mut self,
        id: &str,
        options: &OutboxEventOptions,
    ) -> Result<OutboxEventResult, String> {
        if id.is_empty() {
            return Err("invalid filter".into());
        }
        let (filter, options) = options.query(id);
        Ok(self.query(&[filter], &options)?.event(id))
    }

    /// Open a live subscription for a trusted host.
    fn subscribe(
        &mut self,
        filters: &[Value],
        options: &OutboxSubscribeOptions,
    ) -> Result<Box<dyn OutboxRouterSubscription>, String> {
        let plan = self.plan_read(filters, options)?;
        self.subscribe_with_plan(filters, options, &plan, ApprovalSignal::default())
    }

    /// Sign and publish for trusted host code.
    fn publish(
        &mut self,
        template: &Value,
        options: &OutboxPublishOptions,
    ) -> Result<OutboxPublishResult, String> {
        let plan = self.plan_publish(options)?;
        self.publish_with_plan(template, &plan, &ApprovalSignal::default())
    }

    /// Begin collecting immediately. Poll once before waiting for a notification,
    /// then poll after wakeups and at the deadline. Close the stream to cancel it.
    fn query_stream(
        &mut self,
        filters: &[Value],
        options: &OutboxQueryOptions,
    ) -> Result<Box<dyn OutboxQueryStream>, String> {
        let plan = self.plan_read(filters, options)?;
        self.query_with_plan(filters, options, &plan, ApprovalSignal::default())
    }
}

/// The streaming surface of the web package. Every Rust router supports it.
pub use OutboxRouter as StreamingOutboxRouter;
