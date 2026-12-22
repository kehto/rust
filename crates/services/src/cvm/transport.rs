use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::task::{Wake, Waker};
use std::time::Instant;

use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ApprovalSignal, ServiceEndpoint, ServiceRuntimeContext};
use serde_json::Value;
use uuid::Uuid;

use super::message::canonical_relays;
use super::{
    CvmDiscoverQuery, CvmRequestOptions, CvmResult, CvmServer, CvmServerRef, CvmTransportError::*,
    McpMessageForm, mcp_message_form,
};

/// Opaque identity of a single endpoint's current session with one server.
/// Never share transport signing or authorization state across these keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub struct CvmSessionId(Uuid);

/// Opaque caller request identity, independent of the napplet's JSON-RPC ID.
/// A provider that remaps IDs uses this key when publishing cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CvmRequestHandle(pub(super) Uuid);

/// Host-supplied ContextVM client.
///
/// The service polls these futures on dispatch and during
/// [`kehto_runtime::ServiceHandler::drain_messages`]. Arrange regular host
/// polling while work is pending. Implementations should return promptly from
/// each poll, release pending network work on drop, and check
/// [`CvmTransportExecution::check`] before every delayed side effect.
///
/// Sign, encrypt and authenticate the remote server in the provider. Keep
/// client keys and payment authorization separate per [`CvmSessionId`].
/// The planner selects the exact relay origins before authorization. A provider
/// must use only those authorized origins. Never infer authority to spend from
/// a request's payment option.
pub trait CvmTransport: Send + Sync + 'static {
    /// Select discovery relays without contacting them.
    fn plan_discover(&self, query: &CvmDiscoverQuery) -> CvmResult<Vec<String>> {
        Ok(query.relays.clone())
    }
    /// Select operational relays without contacting them.
    fn plan_request(&self, server: &CvmServerRef) -> CvmResult<Vec<String>> {
        Ok(server.relays.clone())
    }
    /// Return public announcements after applying all requested kind filters.
    /// Unsupported kinds must produce [`super::CvmTransportError::UnsupportedKind`].
    fn discover(
        &self,
        query: &CvmDiscoverQuery,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<Vec<CvmServer>>> + Send;
    /// Deliver one MCP request. Return the authenticated response with its
    /// original JSON-RPC ID restored.
    fn request(
        &self,
        server: &CvmServerRef,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<Value>> + Send;
    /// Deliver a notification or server response without waiting for a reply.
    fn publish(
        &self,
        server: &CvmServerRef,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<()>> + Send;
    /// Cancel a mapped client request. Return false when it already settled.
    fn cancel(
        &self,
        server: &CvmServerRef,
        handle: CvmRequestHandle,
        message: &Value,
        options: &CvmRequestOptions,
        execution: &CvmTransportExecution,
    ) -> impl Future<Output = CvmResult<bool>> + Send;
    /// Release only this session's subscriptions, approvals and pending requests.
    fn close(&self, server: &CvmServerRef, session: CvmSessionId) -> CvmResult<()>;
    /// Release any shared transport resources after the last session closes.
    fn dispose(&self) {}
}

pub(super) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct HostWake(ServiceRuntimeContext);

impl Wake for HostWake {
    fn wake(self: Arc<Self>) {
        self.0.wake();
    }
}

pub(super) fn waker(context: Option<&ServiceRuntimeContext>) -> Waker {
    match context {
        Some(runtime) => Waker::from(Arc::new(HostWake(runtime.clone()))),
        None => Waker::noop().clone(),
    }
}

pub(super) struct SessionEvent {
    pub message: Value,
    pub signal: ApprovalSignal,
}

/// Authority for a single provider operation and its origin-bound event stream.
#[derive(Clone)]
pub struct CvmTransportExecution {
    /// Service-issued handle for cancellation and transport ID mapping.
    pub handle: CvmRequestHandle,
    /// Discovery has no session. Every server interaction has one.
    pub session: Option<CvmSessionId>,
    /// Absolute monotonic limit, including any time spent waiting in the queue.
    pub deadline: Instant,
    clock: Clock,
    signal: ApprovalSignal,
    endpoint: Option<ServiceEndpoint>,
    cancelled: Arc<AtomicBool>,
    payment_requested: Arc<AtomicBool>,
    events: Option<SyncSender<SessionEvent>>,
    waker: Waker,
}

impl CvmTransportExecution {
    pub(super) fn wake(&self) {
        self.waker.wake_by_ref();
    }

    pub(super) fn now(&self) -> Instant {
        (self.clock)()
    }
    /// Fail if this operation expired, was cancelled or lost its authority.
    pub fn check(&self) -> CvmResult<()> {
        if self.cancelled.load(Ordering::Acquire)
            || self.endpoint.as_ref().is_some_and(|e| !e.is_current())
        {
            return Err(SessionClosed);
        }
        if self.signal.aborted() {
            return Err(PolicyDenied);
        }
        if (self.clock)() >= self.deadline {
            return Err(RelayTimeout);
        }
        Ok(())
    }

    /// Enqueue an authenticated notification or server request for this
    /// session only. Returns false on teardown, backpressure, a late progress
    /// event or an invalid message. Payment control stays at the shell.
    pub fn emit(&self, message: Value) -> bool {
        let Some(events) = &self.events else {
            return false;
        };
        if !matches!(
            mcp_message_form(&message),
            Some(McpMessageForm::Request | McpMessageForm::Notification)
        ) {
            return false;
        }
        if message["method"] == "notifications/payment_required" {
            if self.check().is_ok() {
                self.payment_requested.store(true, Ordering::Release);
                self.wake();
            }
            return false;
        }
        if message["method"]
            .as_str()
            .is_some_and(|name| name.starts_with("notifications/payment_"))
            || self.signal.aborted()
            || self.endpoint.as_ref().is_some_and(|e| !e.is_current())
            || (message["method"] == "notifications/progress" && self.check().is_err())
        {
            return false;
        }
        let event = SessionEvent {
            message,
            signal: self.signal.clone(),
        };
        let sent = events.try_send(event).is_ok();
        if sent {
            self.wake();
        }
        sent
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) struct Session {
    pub id: CvmSessionId,
    pub server: CvmServerRef,
    sender: SyncSender<SessionEvent>,
    pub events: Receiver<SessionEvent>,
    pub requests: BTreeMap<String, Instant>,
}

impl Session {
    fn new(server: &CvmServerRef) -> Self {
        let (sender, events) = mpsc::sync_channel(256);
        Self {
            id: CvmSessionId(Uuid::new_v4()),
            server: server.clone(),
            sender,
            events,
            requests: BTreeMap::new(),
        }
    }
}

pub(super) type Sessions = Arc<Mutex<BTreeMap<String, Session>>>;

#[derive(Clone)]
pub(super) struct Lifetime {
    pub deadline: Instant,
    pub clock: Clock,
    pub waker: Waker,
    pub cancelled: Arc<AtomicBool>,
    pub payment_requested: Arc<AtomicBool>,
    pub servers: Arc<Mutex<BTreeSet<String>>>,
}

impl Lifetime {
    pub fn remaining(&self) -> CvmResult<u64> {
        let now = (self.clock)();
        if now >= self.deadline {
            return Err(RelayTimeout);
        }
        Ok((self.deadline - now).as_millis().max(1) as u64)
    }
}

/// A work item may perform several registry operations, all under the same deadline.
pub(super) struct Call<T> {
    pub transport: Arc<T>,
    pub window: String,
    pub endpoint: Option<ServiceEndpoint>,
    pub runtime: Option<ServiceRuntimeContext>,
    pub lifetime: Lifetime,
    pub sessions: Sessions,
    pub handle: CvmRequestHandle,
    pub options: CvmRequestOptions,
}

impl<T: CvmTransport> Call<T> {
    pub fn authorize(
        &self,
        server: Option<&CvmServerRef>,
        relays: &[String],
    ) -> CvmResult<CvmTransportExecution> {
        self.lifetime.remaining()?;
        let mut signal = ApprovalSignal::default();
        if let Some(runtime) = &self.runtime {
            let operation = if server.is_some() {
                "cvm.request"
            } else {
                "cvm.discover"
            };
            let required = requirements(operation, relays, server);
            signal = runtime
                .authorize_with_signal(&self.window, operation, &required)
                .map_err(|status| {
                    Remote(crate::approval_failure(status, "policy denied").into())
                })?;
        }
        let mut execution = CvmTransportExecution {
            handle: self.handle,
            session: None,
            deadline: self.lifetime.deadline,
            clock: self.lifetime.clock.clone(),
            waker: self.lifetime.waker.clone(),
            signal,
            endpoint: self.endpoint.clone(),
            cancelled: self.lifetime.cancelled.clone(),
            payment_requested: self.lifetime.payment_requested.clone(),
            events: None,
        };
        execution.check()?;
        if let Some(server) = server {
            lock(&self.lifetime.servers).insert(server.pubkey.clone());
            let mut sessions = lock(&self.sessions);
            let session = sessions
                .entry(server.pubkey.clone())
                .or_insert_with(|| Session::new(server));
            execution.session = Some(session.id);
            execution.events = Some(session.sender.clone());
        }
        Ok(execution)
    }

    pub fn prepare(
        &self,
        server: &CvmServerRef,
    ) -> CvmResult<(CvmServerRef, CvmTransportExecution, CvmRequestOptions)> {
        let mut target = server.clone();
        target.relays = canonical_relays(&self.transport.plan_request(server)?)?;
        let execution = self.authorize(Some(&target), &target.relays)?;
        let mut options = self.options.clone();
        options.timeout_ms = self.lifetime.remaining()?;
        Ok((target, execution, options))
    }

    pub async fn request(&self, server: &CvmServerRef, message: &Value) -> CvmResult<Value> {
        let (server, execution, options) = self.prepare(server)?;
        let response = self
            .transport
            .request(&server, message, &options, &execution)
            .await?;
        execution.check()?;
        if response["method"] == "notifications/payment_required"
            || response["error"]["code"] == -32042
        {
            return Err(options.payment.unsupported());
        }
        if mcp_message_form(&response) != Some(McpMessageForm::Response)
            || response["id"] != message["id"]
        {
            return Err(InvalidMessage);
        }
        Ok(response)
    }

    pub async fn discover(&self, mut query: CvmDiscoverQuery) -> CvmResult<Value> {
        if query.kinds.as_ref().is_some_and(Vec::is_empty) {
            return Ok(serde_json::json!({"servers":[]}));
        }
        query.relays = canonical_relays(&self.transport.plan_discover(&query)?)?;
        let execution = self.authorize(None, &query.relays)?;
        let mut servers = self.transport.discover(&query, &execution).await?;
        execution.check()?;
        if let Some(limit) = query.limit {
            servers.truncate(limit);
        }
        Ok(serde_json::json!({"servers":servers}))
    }
}

fn requirements(
    operation: &str,
    relays: &[String],
    server: Option<&CvmServerRef>,
) -> Vec<PermissionRequirement> {
    let mut requirements = vec![PermissionRequirement::interface("cvm")];
    if let Some(server) = server {
        requirements.push(PermissionRequirement {
            category: PermissionCategory::Resource,
            domain: "cvm".into(),
            operation: operation.into(),
            scope: PermissionScope::exact(format!("cvm:server:{}", server.pubkey)),
        });
    }
    requirements.extend(relays.iter().map(|origin| PermissionRequirement {
        category: PermissionCategory::Network,
        domain: "cvm".into(),
        operation: operation.into(),
        scope: PermissionScope::origin(origin),
    }));
    requirements
}
