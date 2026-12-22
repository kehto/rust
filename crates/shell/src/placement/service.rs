//! Dedicated service threads and runtime-side forwarding handlers.

use super::channel::{LINK_CAPACITY, Monitor, Worker, deadline};
use super::media::{self, MediaSender};
use super::routes::{Origin, Routes, Ticket, UNAVAILABLE};
use super::{
    MediaPort, NamedMediaPort, RuntimeWorkerPolicy, SERVICE_WORKER_FAILED_WARNING_ID,
    ServicePlacement, ServiceWorkerStats, WorkerError, relay_execution_failure,
    resolve_runtime_worker_policy,
};
use kehto_runtime::{
    MessageCapabilities, RelayOperationPlan, RelayPlanPoller, ServiceDescriptor, ServiceHandler,
    ServiceRuntimeContext,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

/// Resources handed to a trusted native worker factory.
pub struct WorkerSetupContext {
    /// Registered service name, or `runtime` for the kernel.
    pub name: String,
    /// Resolved worker policy.
    pub policy: RuntimeWorkerPolicy,
    /// Named media channels. Ports sent before the first read stay queued.
    pub media_ports: Receiver<NamedMediaPort>,
}

impl WorkerSetupContext {
    pub(super) fn channel(name: &str, policy: RuntimeWorkerPolicy) -> (Self, MediaSender) {
        let (sender, media_ports) = mpsc::sync_channel(32);
        (
            Self {
                name: name.into(),
                policy,
                media_ports,
            },
            sender,
        )
    }
}

/// Context passed to a dedicated service factory.
pub type ServiceWorkerSetupContext = WorkerSetupContext;

/// Create the service on its owning thread.
pub type ServiceWorkerSetupFunction =
    Box<dyn FnOnce(ServiceWorkerSetupContext) -> Result<Box<dyn ServiceHandler>, String> + Send>;

/// Worker factory for a single registered service.
pub struct ServiceWorkerOptions {
    /// Invoked once on the worker thread, before the runtime can dispatch requests.
    pub setup: ServiceWorkerSetupFunction,
}

impl ServiceWorkerOptions {
    /// Move an existing handler into a worker.
    pub fn new(service: impl ServiceHandler + 'static) -> Self {
        Self::setup(move |_| Ok(service))
    }

    /// Build a handler on the worker thread, optionally retaining its media inbox.
    pub fn setup<S: ServiceHandler + 'static>(
        setup: impl FnOnce(ServiceWorkerSetupContext) -> Result<S, String> + Send + 'static,
    ) -> Self {
        Self {
            setup: Box::new(move |context| setup(context).map(|service| Box::new(service) as _)),
        }
    }
}

/// Validate the entire placement map before starting any thread.
/// A service already registered on the runtime cannot also be worker-placed.
pub fn worker_placed_services(
    registered: &[String],
    placement: &BTreeMap<String, ServicePlacement>,
    workers: &BTreeMap<String, ServiceWorkerOptions>,
    runtime_in_worker: bool,
) -> Result<Vec<String>, WorkerError> {
    let mut names = Vec::new();
    for (name, location) in placement {
        if *location == ServicePlacement::Runtime {
            continue;
        }
        if !runtime_in_worker {
            return Err(WorkerError::RequiresWorker(name.clone()));
        }
        if !workers.contains_key(name) {
            return Err(WorkerError::MissingWorker(name.clone()));
        }
        if registered.contains(name) {
            return Err(WorkerError::Conflict(name.clone()));
        }
        names.push(name.clone());
    }
    Ok(names)
}

struct Description {
    descriptor: ServiceDescriptor,
    requests: MessageCapabilities,
    pushes: MessageCapabilities,
}

struct Reply {
    ticket: Ticket,
    window: String,
    message: Value,
    from_poll: bool,
}

struct Service {
    handler: Box<dyn ServiceHandler>,
    output: Output,
}

struct Output {
    replies: SyncSender<Reply>,
    overflow: Arc<AtomicBool>,
}

impl Output {
    fn respond(&self, reply: Reply) {
        // Never block a control call behind a full return channel. Losing an
        // execution result invalidates the link and ends every live operation.
        if self.replies.try_send(reply).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
    }
}

impl Service {
    fn forward(&mut self, window: String, message: Value, ticket: Ticket, request: Request) {
        let mut send = |message| {
            self.output.respond(Reply {
                ticket: ticket.clone(),
                window: window.clone(),
                message,
                from_poll: false,
            })
        };
        match request {
            Request::Message => self.handler.handle_message(&window, &message, &mut send),
            Request::Denied(reason) => self
                .handler
                .on_permission_denied(&window, &message, &reason, &mut send),
            Request::Execute(plan) => self
                .handler
                .execute_relay_operation(&window, &message, &plan, &mut send),
        }
    }

    fn poll(&mut self, through: u64) {
        self.handler.drain_messages(&mut |window, message| {
            self.output.respond(Reply {
                ticket: Ticket::poll(through),
                window: window.into(),
                message,
                from_poll: true,
            });
        });
    }
}

enum Request {
    Message,
    Denied(String),
    Execute(RelayOperationPlan),
}

#[derive(Clone)]
pub(super) struct ServiceHandle {
    monitor: Monitor,
    media: MediaSender,
    overflow: Arc<AtomicBool>,
}

impl ServiceHandle {
    pub(super) fn available(&self) -> bool {
        self.monitor.available() && !self.overflow.load(Ordering::Acquire)
    }

    pub(super) fn stats(&self) -> ServiceWorkerStats {
        self.monitor.stats()
    }

    pub(super) fn attach(&self, name: String, port: MediaPort) -> Result<(), WorkerError> {
        media::attach(&self.media, name, port)
    }
}

/// A runtime-facing handler for a dedicated native service thread.
///
/// Calls and lifecycle hooks share one ordered queue. Responses arrive through
/// [`ServiceHandler::drain_messages`], which a runtime polls from its event loop.
/// The runtime still checks the recipient's grant before delivery.
pub struct ForwardedService {
    worker: Worker<Service>,
    pub(super) handle: ServiceHandle,
    description: Description,
    replies: Receiver<Reply>,
    routes: Routes,
    context: Option<ServiceRuntimeContext>,
    policy: RuntimeWorkerPolicy,
    polling: Arc<AtomicBool>,
    warned: bool,
}

/// Start a dedicated service and wait for its descriptor. A failed or timed-out
/// factory never appears in the runtime registry.
///
/// ```
/// use kehto_runtime::{ServiceDescriptor, ServiceHandler};
/// use kehto_shell::{start_service_worker, ServiceWorkerOptions};
/// use serde_json::Value;
///
/// fn place(service: impl ServiceHandler + 'static) -> Result<(), kehto_shell::WorkerError> {
///     let worker = start_service_worker("theme", ServiceWorkerOptions::new(service), Default::default())?;
///     assert!(worker.is_available());
///     Ok(())
/// }
/// ```
pub fn start_service_worker(
    name: &str,
    options: ServiceWorkerOptions,
    policy: RuntimeWorkerPolicy,
) -> Result<ForwardedService, WorkerError> {
    let policy = resolve_runtime_worker_policy(policy);
    let (context, media) = WorkerSetupContext::channel(name, policy);
    let (sender, replies) = mpsc::sync_channel(LINK_CAPACITY);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let (worker, description) =
        Worker::start(name, deadline(policy.service_start_timeout_ms), move || {
            let handler = (options.setup)(context).map_err(WorkerError::SetupFailed)?;
            let description = Description {
                descriptor: handler.descriptor(),
                requests: handler.message_capabilities(),
                pushes: handler.push_capabilities(),
            };
            Ok((
                Service {
                    handler,
                    output: Output {
                        replies: sender,
                        overflow: lost,
                    },
                },
                description,
            ))
        })?;
    let handle = ServiceHandle {
        monitor: worker.monitor.clone(),
        media,
        overflow,
    };
    Ok(ForwardedService {
        worker,
        handle,
        description,
        replies,
        routes: Routes::default(),
        context: None,
        policy,
        polling: Arc::default(),
        warned: false,
    })
}

impl ForwardedService {
    /// True while the dedicated worker can accept messages.
    pub fn is_available(&self) -> bool {
        self.handle.available()
    }

    /// Report completed commands and elapsed processing time.
    pub fn stats(&self) -> ServiceWorkerStats {
        self.handle.stats()
    }

    /// Current ordinary and relay execution route counts, respectively.
    pub fn route_counts(&self) -> (usize, usize) {
        self.routes.counts()
    }

    /// Transfer a host media endpoint to the service's setup inbox.
    pub fn attach_media_port(
        &self,
        name: impl Into<String>,
        port: MediaPort,
    ) -> Result<(), WorkerError> {
        self.handle.attach(name.into(), port)
    }

    /// Wait for preceding requests and collect available backend events on the
    /// worker. Call `drain_messages` to consume replies on the runtime thread.
    pub fn flush(&self) -> Result<(), WorkerError> {
        let through = self.routes.sequence;
        self.worker
            .call(deadline(self.policy.rpc_timeout_ms), move |state| {
                state.poll(through)
            })
    }

    /// Disconnect a failed link. The next drain ends all pending executions once.
    pub fn fail(&self) {
        self.worker.terminate();
    }

    fn post(&self, job: impl FnOnce(&mut Service) + Send + 'static) {
        if self.worker.post(job).is_err() {
            self.fail();
        }
    }

    fn forward(
        &mut self,
        window: &str,
        message: &Value,
        request: Request,
        send: &mut dyn FnMut(Value),
    ) {
        let execute = matches!(request, Request::Execute(_));
        if !self.is_available() {
            if !self.warned {
                self.warned = true;
                eprintln!(
                    "[{SERVICE_WORKER_FAILED_WARNING_ID}] Restart the failed service before sending more requests. Warned once per service."
                );
            }
            if execute && let Some(reply) = relay_execution_failure(message, UNAVAILABLE) {
                send(reply);
            }
            return;
        }
        let recipient = self
            .context
            .as_ref()
            .and_then(|context| Origin::capture(context, window));
        // ACL revocation may retire the endpoint before sending relay.close.
        // The close must still release backend resources.
        let closing = message["type"] == "relay.close";
        if self.context.is_some() && recipient.is_none() && !closing {
            return;
        }
        let ticket = self.routes.open(
            window,
            message,
            recipient.clone(),
            execute,
            self.policy.max_pending_service_requests,
        );
        let window = window.to_owned();
        let message = message.clone();
        self.post(move |service| {
            if closing || ticket.can_dispatch(&window, &recipient) {
                service.forward(window, message, ticket, request);
            }
        });
    }
}

impl ServiceHandler for ForwardedService {
    fn descriptor(&self) -> ServiceDescriptor {
        self.description.descriptor.clone()
    }

    fn message_capabilities(&self) -> MessageCapabilities {
        self.description.requests.clone()
    }

    fn push_capabilities(&self) -> MessageCapabilities {
        self.description.pushes.clone()
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        // The native attachment is Send. Capability checks and authorizations
        // consult the runtime's live view even after a thread boundary.
        self.context = Some(context.clone());
        // The host may use a retained service controller as soon as setup
        // returns. Wait for attachment before exposing that controller.
        if self
            .worker
            .call(
                deadline(self.policy.service_start_timeout_ms),
                move |service| service.handler.on_registered(context),
            )
            .is_err()
        {
            self.fail();
        }
    }

    fn on_unregistered(&mut self) {
        self.context = None;
        self.routes.retire_all();
        self.post(|service| service.handler.on_unregistered());
    }

    fn on_window_destroyed(&mut self, window_id: &str) {
        self.routes.retire(window_id, None);
        let window = window_id.to_owned();
        self.post(move |service| service.handler.on_window_destroyed(&window));
    }

    fn on_permission_revoked(&mut self, window_id: &str) {
        self.routes.retire(window_id, None);
        let window = window_id.to_owned();
        self.post(move |service| service.handler.on_permission_revoked(&window));
    }

    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        self.routes.retire(window_id, capability);
        let window = window_id.to_owned();
        let capability = capability.map(String::from);
        self.post(move |service| {
            service
                .handler
                .on_capability_revoked(&window, capability.as_deref())
        });
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        self.forward(window_id, message, Request::Message, send);
    }

    fn on_permission_denied(
        &mut self,
        window_id: &str,
        message: &Value,
        reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        self.forward(window_id, message, Request::Denied(reason.to_owned()), send);
    }

    fn plan_relay_operation_async(
        &mut self,
        window_id: &str,
        message: &Value,
    ) -> Option<RelayPlanPoller> {
        Some(super::planning::plan_async(
            &self.worker,
            |service| service.handler.as_mut(),
            window_id.to_owned(),
            message.clone(),
            self.policy.service_plan_timeout_ms,
        ))
    }

    fn plan_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
    ) -> Option<Result<RelayOperationPlan, String>> {
        let window = window_id.to_owned();
        let message = message.clone();
        self.worker
            .call(
                deadline(self.policy.service_plan_timeout_ms),
                move |service| service.handler.plan_relay_operation(&window, &message),
            )
            .unwrap_or_else(|_| Some(Err(UNAVAILABLE.into())))
    }

    fn execute_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        send: &mut dyn FnMut(Value),
    ) {
        self.forward(window_id, message, Request::Execute(plan.clone()), send);
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        if !self.is_available() {
            self.fail();
            self.routes.fail(send);
            return;
        }
        // Only one backend poll can be pending even if the UI polls faster.
        if !self.polling.swap(true, Ordering::AcqRel) {
            let polling = self.polling.clone();
            let through = self.routes.sequence;
            self.post(move |service| {
                service.poll(through);
                polling.store(false, Ordering::Release);
            });
        }
        for reply in self.replies.try_iter().take(LINK_CAPACITY) {
            self.routes.deliver(
                &reply.window,
                &reply.ticket,
                reply.message,
                reply.from_poll,
                send,
            );
        }
    }
}
