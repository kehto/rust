use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};
use uuid::Uuid;

use super::admission::{Cancellation, Job, Owner, Reply, Task};
use super::message::{discovery, id_key, options, server_ref};
use super::registry::registry;
use super::transport::{Call, Clock, Lifetime, lock};
use super::{
    CvmConcurrencyOptions, CvmRegistryFamily, CvmRequestHandle, CvmRequestOptions, CvmResult,
    CvmTransport, CvmTransportError::*, DEFAULT_CVM_TIMEOUT_MS, MAX_CVM_TIMEOUT_MS, McpMessageForm,
    mcp_message_form,
};

/// Configuration for [`create_cvm_service`].
pub struct CvmServiceOptions<T> {
    /// Host implementation of the encrypted MCP-over-Nostr transport.
    pub transport: T,
    /// Host-configured registry families. Empty disables the registry.
    pub registry: Vec<CvmRegistryFamily>,
    /// Independent running and waiting limits for each endpoint.
    pub concurrency: CvmConcurrencyOptions,
    /// How long a napplet may answer a server request.
    pub server_request_timeout_ms: u64,
    /// Lower the maximum accepted request duration. Durations above the limit fail.
    pub max_timeout_ms: u64,
    clock: Clock,
}

impl<T> CvmServiceOptions<T> {
    /// Create a host configuration with eight active and 32 waiting slots per endpoint.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            registry: Vec::new(),
            concurrency: CvmConcurrencyOptions::default(),
            server_request_timeout_ms: DEFAULT_CVM_TIMEOUT_MS,
            max_timeout_ms: MAX_CVM_TIMEOUT_MS,
            clock: Arc::new(Instant::now),
        }
    }

    /// Supply a monotonic clock for an embedded event loop or deterministic tests.
    pub fn with_clock(mut self, clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }
}

/// A ContextVM bridge with per-registration queues, sessions and correlation books.
pub struct CvmService<T: CvmTransport> {
    transport: Arc<T>,
    registry: Arc<[CvmRegistryFamily]>,
    concurrency: CvmConcurrencyOptions,
    server_timeout: Duration,
    max_timeout_ms: u64,
    clock: Clock,
    owners: BTreeMap<String, Owner>,
    runtime: Option<ServiceRuntimeContext>,
    disposed: bool,
}

fn validate_registry(families: &[CvmRegistryFamily]) -> CvmResult<()> {
    for family in families {
        if family.family.trim().is_empty()
            || !super::message::hex_key(&family.server.pubkey)
            || family
                .tools
                .iter()
                .any(|tool| tool.name.is_empty() || !super::message::hex_key(&tool.schema_hash))
        {
            return Err(InvalidRequest);
        }
    }
    Ok(())
}

/// Create the NAP-CVM handler. The injected provider controls network I/O.
/// Call [`ServiceHandler::drain_messages`] on your event loop to advance pending
/// futures, deadlines and server events. When registered, the provider forwards
/// task wakes and inbound events to the runtime's delivery callback. Continue
/// polling for deadlines even if the network is idle. Synchronously ready results
/// are returned during [`ServiceHandler::handle_message`].
///
/// The Rust transport requires distinct `publish` and `cancel` operations, avoiding
/// the legacy web transport fallbacks that can wait for an impossible reply or
/// send an unmapped client ID.
pub fn create_cvm_service<T: CvmTransport>(
    options: CvmServiceOptions<T>,
) -> CvmResult<CvmService<T>> {
    if options.concurrency.max_in_flight == 0 {
        return Err(InvalidRequest);
    }
    if [options.server_request_timeout_ms, options.max_timeout_ms]
        .iter()
        .any(|n| !(1..=MAX_CVM_TIMEOUT_MS).contains(n))
    {
        return Err(InvalidTimeout);
    }
    validate_registry(&options.registry)?;
    Ok(CvmService {
        transport: Arc::new(options.transport),
        registry: options.registry.into(),
        concurrency: options.concurrency,
        server_timeout: Duration::from_millis(options.server_request_timeout_ms),
        max_timeout_ms: options.max_timeout_ms,
        clock: options.clock,
        owners: BTreeMap::new(),
        runtime: None,
        disposed: false,
    })
}

impl<T: CvmTransport> CvmService<T> {
    /// Number of active operations charged to this endpoint.
    pub fn in_flight(&self, window_id: &str) -> usize {
        self.owners.get(window_id).map_or(0, Owner::active)
    }
    /// Number of waiting operations charged to this endpoint.
    pub fn queued(&self, window_id: &str) -> usize {
        self.owners.get(window_id).map_or(0, Owner::queued)
    }

    /// End every session and release transport resources exactly once.
    pub fn dispose(&mut self) {
        if !self.disposed {
            self.disposed = true;
            self.on_unregistered();
            self.transport.dispose();
        }
    }

    fn call(
        &self,
        owner: &Owner,
        window: &str,
        options: CvmRequestOptions,
        now: Instant,
    ) -> Call<T> {
        Call {
            transport: self.transport.clone(),
            window: window.into(),
            endpoint: owner.endpoint.clone(),
            runtime: self.runtime.clone(),
            lifetime: Lifetime {
                deadline: now + Duration::from_millis(options.timeout_ms),
                clock: self.clock.clone(),
                waker: super::transport::waker(self.runtime.as_ref()),
                cancelled: Arc::default(),
                payment_requested: Arc::default(),
                servers: Arc::default(),
            },
            sessions: owner.sessions.clone(),
            handle: CvmRequestHandle(Uuid::new_v4()),
            options,
        }
    }

    fn request(
        &self,
        owner: &mut Owner,
        window: &str,
        message: &Value,
        now: Instant,
        send: &mut dyn FnMut(Value),
    ) -> CvmResult<Option<Pending>> {
        let server = server_ref(&message["server"])?;
        let mcp = message["message"].clone();
        let form = mcp_message_form(&mcp).ok_or(InvalidMessage)?;
        let options = options(message.get("options"), self.max_timeout_ms)?;
        if mcp["method"]
            .as_str()
            .is_some_and(|name| name.starts_with("notifications/payment_"))
        {
            return Err(PolicyDenied);
        }
        let call = self.call(owner, window, options, now);
        lock(&call.lifetime.servers).insert(server.pubkey.clone());
        let mut cancel = false;
        let mut target = None;
        match form {
            McpMessageForm::Request => {
                match owner
                    .claims
                    .entry((server.pubkey.clone(), id_key(&mcp["id"])))
                {
                    Entry::Vacant(slot) => {
                        slot.insert(call.handle);
                    }
                    Entry::Occupied(_) => return Err(InvalidMessage),
                }
            }
            McpMessageForm::Response => {
                if !owner.take_response(&server.pubkey, &mcp["id"], now) {
                    return Err(InvalidMessage);
                }
            }
            McpMessageForm::Notification if mcp["method"] == "notifications/cancelled" => {
                cancel = true;
                match owner.cancellation(&server.pubkey, &mcp["params"]["requestId"], send)? {
                    Cancellation::Local => return Ok(None),
                    Cancellation::Publish(handle) => target = handle,
                }
            }
            McpMessageForm::Notification => {}
        }
        let mut pending = Pending::new(call, move |call| {
            Box::pin(async move {
                if form == McpMessageForm::Request {
                    let response = call.request(&server, &mcp).await?;
                    return Ok(json!({"message":response}));
                }
                let (server, execution, options) = call.prepare(&server)?;
                if let Some(handle) = target {
                    call.transport
                        .cancel(&server, handle, &mcp, &options, &execution)
                        .await?;
                } else if !cancel {
                    call.transport
                        .publish(&server, &mcp, &options, &execution)
                        .await?;
                }
                execution.check()?;
                Ok(json!({}))
            })
        });
        pending.cancellation = cancel;
        pending.target = target;
        Ok(Some(pending))
    }

    fn prepare(
        &self,
        owner: &mut Owner,
        window: &str,
        message: &Value,
        send: &mut dyn FnMut(Value),
    ) -> CvmResult<Option<Pending>> {
        let now = (self.clock)();
        match message["type"].as_str() {
            Some("cvm.discover") => {
                let query = discovery(message.get("query"))?;
                let call = self.call(owner, window, CvmRequestOptions::default(), now);
                Ok(Some(Pending::new(call, |call| {
                    Box::pin(async move { call.discover(query).await })
                })))
            }
            Some("cvm.close") => {
                let server = server_ref(&message["server"])?;
                owner.close(self.transport.as_ref(), &server.pubkey, send)?;
                Ok(None)
            }
            Some("cvm.request") => self.request(owner, window, message, now, send),
            _ => {
                let options = options(message.get("options"), self.max_timeout_ms)?;
                let call = self.call(owner, window, options, now);
                let message = message.clone();
                let families = self.registry.clone();
                Ok(Some(Pending::new(call, |call| {
                    Box::pin(async move { registry(&call, &message, &families).await })
                })))
            }
        }
    }
}

struct Pending {
    lifetime: Lifetime,
    payment: super::CvmPayment,
    handle: CvmRequestHandle,
    work: Task,
    cancellation: bool,
    target: Option<CvmRequestHandle>,
}

impl Pending {
    fn new<T>(call: Call<T>, task: impl FnOnce(Call<T>) -> Task) -> Self {
        Self {
            lifetime: call.lifetime.clone(),
            payment: call.options.payment,
            handle: call.handle,
            work: task(call),
            cancellation: false,
            target: None,
        }
    }

    fn job(self, reply: Reply) -> Job {
        Job {
            reply,
            lifetime: self.lifetime,
            payment: self.payment,
            handle: self.handle,
            work: self.work,
            cancellation: self.cancellation,
            target: self.target,
        }
    }
}

impl<T: CvmTransport> ServiceHandler for CvmService<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        let mut descriptor = ServiceDescriptor::new("cvm", "1.0.0");
        descriptor.description = Some("NAP-CVM ContextVM bridge — MCP over Nostr".into());
        descriptor
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let Some(reply) = Reply::from_message(message) else {
            return;
        };
        if self.disposed {
            reply.send(Err(SessionClosed), send);
            return;
        }
        let mut owner = self.owners.remove(window).unwrap_or_default();
        if !owner.current() {
            owner.retire(self.transport.as_ref());
            owner = Owner::default();
        }
        if let Some(runtime) = &self.runtime {
            let Some(endpoint) = runtime.endpoint(window) else {
                return;
            };
            owner.endpoint = Some(endpoint);
        }
        match self.prepare(&mut owner, window, message, send) {
            Ok(Some(pending)) => owner.admit(pending.job(reply), self.concurrency, send),
            Ok(None) => reply.send(Ok(json!({})), send),
            Err(error) => reply.send(Err(error), send),
        }
        owner.advance(self.concurrency, (self.clock)(), self.server_timeout, send);
        self.owners.insert(window.into(), owner);
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        let mut stale = Vec::new();
        for (window, owner) in &mut self.owners {
            if !owner.current() {
                stale.push(window.clone());
                continue;
            }
            let mut deliver = |reply| send(window, reply);
            owner.advance(
                self.concurrency,
                (self.clock)(),
                self.server_timeout,
                &mut deliver,
            );
        }
        for window in stale {
            self.on_window_destroyed(&window);
        }
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.on_unregistered();
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.runtime = None;
        for owner in std::mem::take(&mut self.owners).into_values() {
            owner.retire(self.transport.as_ref());
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        if let Some(owner) = self.owners.remove(window) {
            owner.retire(self.transport.as_ref());
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none_or(|cap| cap == "cvm:call") {
            self.on_window_destroyed(window);
        }
    }

    fn on_permission_denied(
        &mut self,
        _window: &str,
        message: &Value,
        _reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        if let Some(reply) = Reply::from_message(message) {
            reply.send(Err(PolicyDenied), send);
        }
    }
}

impl<T: CvmTransport> Drop for CvmService<T> {
    fn drop(&mut self) {
        self.dispose();
    }
}
