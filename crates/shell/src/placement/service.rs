//! Dedicated service threads and runtime-side forwarding handlers.

use super::channel::{LINK_CAPACITY, Monitor, Worker, deadline};
use super::media::{self, MediaSender};
use super::routes::{Origin, Routes, Ticket, UNAVAILABLE};
use super::{
    MediaPort, RuntimeWorkerPolicy, ServicePlacement, ServiceWorkerStats, WorkerError,
    WorkerSetupContext, relay_execution_failure, resolve_runtime_worker_policy,
};
use kehto_runtime::{
    ApprovalSignal, DeliveryWaker, MessageCapabilities, RelayOperationPlan, RelayPlanPoller,
    RelayPlanningServiceHandler, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

/// Context passed to a dedicated service factory.
pub type ServiceWorkerSetupContext = WorkerSetupContext;

/// Create the service on its owning thread.
pub type ServiceWorkerSetupFunction =
    Box<dyn FnOnce(ServiceWorkerSetupContext) -> Result<Box<dyn ServiceHandler>, String> + Send>;

/// Worker factory for a single registered service.
pub struct ServiceWorkerOptions {
    /// Invoked once on the worker thread, before the runtime can dispatch requests.
    pub setup: ServiceWorkerSetupFunction,
    /// Optional worker wake override. Schedule a later drain without re-entering the runtime.
    /// By default an attached service uses its runtime's delivery waker.
    pub on_deliveries_pending: Option<DeliveryWaker>,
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
            on_deliveries_pending: None,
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
    has_planner: bool,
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

const REPLY_OVERFLOW: &str = "reply queue is full";

struct Output {
    monitor: Monitor,
    pending: bool,
    replies: SyncSender<Reply>,
    overflow: Arc<AtomicBool>,
}

impl Output {
    fn respond(&mut self, reply: Reply) {
        // Never block a control call behind a full return channel. Losing an
        // execution result invalidates the link and ends every live operation.
        if self.replies.try_send(reply).is_err() {
            self.overflow.store(true, Ordering::Release);
        }
        self.pending = true;
    }

    fn notify(&mut self) {
        // A service may hold a lock while invoking its send callback. Wait
        // until the handler has returned before calling host code.
        if std::mem::take(&mut self.pending) {
            if self.overflow.load(Ordering::Acquire) {
                self.monitor.stop(Some(REPLY_OVERFLOW));
            } else {
                self.monitor.notify();
            }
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
            Request::Execute(plan, signal) => {
                // A service may withdraw its planner after approval. Never
                // route an authorized operation through its generic handler.
                if let Some(planner) = self.handler.relay_planner() {
                    planner.execute_relay_operation(
                        &window,
                        &message,
                        &plan,
                        &signal,
                        &mut |reply| {
                            if !signal.aborted() {
                                send(reply);
                            }
                        },
                    );
                } else if !signal.aborted()
                    && let Some(reply) = relay_execution_failure(&message, UNAVAILABLE)
                {
                    send(reply);
                }
            }
        }
        self.output.notify();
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
        self.output.notify();
    }
}

enum Request {
    Message,
    Denied(String),
    Execute(RelayOperationPlan, ApprovalSignal),
}

#[derive(Clone)]
pub(super) struct ServiceHandle {
    monitor: Monitor,
    media: MediaSender,
    overflow: Arc<AtomicBool>,
}

impl ServiceHandle {
    pub(super) fn detach(&self) {
        self.monitor.detach();
    }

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
    pending_polls: Arc<AtomicU8>,
    waker: Option<DeliveryWaker>,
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
    let service = launch(name, options, policy)?;
    let name = name.to_owned();
    service
        .worker
        .monitor
        .on_failure(move |_| super::failure::warn_service_failure(&name));
    Ok(service)
}

// During startup the runtime reports failures synchronously. Only arm the
// one-shot link observer after successful registration, before dispatch.
pub(super) fn register(
    runtime: &mut kehto_runtime::Runtime,
    name: &str,
    options: ServiceWorkerOptions,
    policy: RuntimeWorkerPolicy,
    observers: &super::failure::Observers,
    owner: &Monitor,
) -> Result<ServiceHandle, WorkerError> {
    let service = launch(name, options, policy)?;
    // The outer setup deadline can expire while a service factory runs.
    // Do not attach its handler to a runtime that already lost its host.
    owner.ensure_available()?;
    let handle = service.handle.clone();
    runtime.register_service(name, service);
    if !handle.available() {
        return Err(WorkerError::SetupFailed(format!(
            "{name} registration failed"
        )));
    }
    let observers = observers.clone();
    let name = name.to_owned();
    handle
        .monitor
        .on_failure(move |reason| observers.service_failed(&name, reason));
    Ok(handle)
}

fn launch(
    name: &str,
    options: ServiceWorkerOptions,
    policy: RuntimeWorkerPolicy,
) -> Result<ForwardedService, WorkerError> {
    let policy = resolve_runtime_worker_policy(policy);
    let (context, media) = WorkerSetupContext::channel(name, policy);
    let (sender, replies) = mpsc::sync_channel(LINK_CAPACITY);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let (worker, description) = Worker::start(
        name,
        deadline(policy.service_start_timeout_ms),
        |_| None,
        move |monitor| {
            let mut handler = (options.setup)(context).map_err(WorkerError::SetupFailed)?;
            let description = Description {
                descriptor: handler.descriptor(),
                has_planner: handler.relay_planner().is_some(),
                requests: handler.message_capabilities(),
                pushes: handler.push_capabilities(),
            };
            Ok((
                Service {
                    handler,
                    output: Output {
                        pending: false,
                        monitor,
                        replies: sender,
                        overflow: lost,
                    },
                },
                description,
            ))
        },
    )?;
    worker
        .monitor
        .set_waker(options.on_deliveries_pending.clone());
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
        pending_polls: Arc::default(),
        waker: options.on_deliveries_pending,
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
        let detail = if self.handle.overflow.load(Ordering::Acquire) {
            REPLY_OVERFLOW
        } else {
            "service link failed"
        };
        self.worker.terminate(Some(detail));
    }

    fn post(&self, job: impl FnOnce(&mut Service) + Send + 'static) {
        if let Err(error) = self.worker.post(job) {
            self.worker.terminate(Some(&error.to_string()));
        }
    }

    fn forward(
        &mut self,
        window: &str,
        message: &Value,
        request: Request,
        send: &mut dyn FnMut(Value),
    ) {
        let execute = match &request {
            Request::Execute(_, signal) if signal.aborted() => return,
            Request::Execute(_, signal) => Some(signal),
            _ => None,
        };
        if !self.is_available() {
            if execute.is_some()
                && let Some(reply) = relay_execution_failure(message, UNAVAILABLE)
            {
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
        let Some(ticket) = self.routes.open(
            window,
            message,
            recipient.clone(),
            execute,
            self.policy.max_pending_service_requests,
        ) else {
            return;
        };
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
        // The handler may have served a different host before this attachment.
        self.routes.retire_all();
        self.worker
            .monitor
            .set_waker(self.waker.clone().or_else(|| context.delivery_waker()));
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
        self.handle.detach();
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

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        // A failed link still represents a paired handler. Its plan resolves
        // as unavailable, distinct from a service that never had a planner.
        self.description.has_planner.then_some(self)
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.worker.monitor.rearm();
        self.routes.prune_cancelled();
        if !self.is_available() {
            self.fail();
            self.routes.fail(send);
            return;
        }
        // Keep one poll in flight. A wake can arrive after that poll has read
        // its backend but before it returns. In that case the host needs
        // another wake to poll again with the latest route sequence.
        let previous = self
            .pending_polls
            .update(Ordering::AcqRel, Ordering::Acquire, |n| (n + 1).min(2));
        if previous == 0 {
            let pending = self.pending_polls.clone();
            let through = self.routes.sequence;
            self.post(move |service| {
                service.poll(through);
                if pending.swap(0, Ordering::AcqRel) == 2 {
                    service.output.monitor.notify();
                }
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

impl RelayPlanningServiceHandler for ForwardedService {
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
    ) -> Result<RelayOperationPlan, String> {
        let window = window_id.to_owned();
        let message = message.clone();
        self.worker
            .call(
                deadline(self.policy.service_plan_timeout_ms),
                move |service| super::planning::plan(service.handler.as_mut(), &window, &message),
            )
            .unwrap_or_else(|_| Err(UNAVAILABLE.into()))
    }

    fn execute_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        self.forward(
            window_id,
            message,
            Request::Execute(plan.clone(), signal.clone()),
            send,
        );
    }
}

impl Drop for ForwardedService {
    fn drop(&mut self) {
        self.handle.detach();
    }
}
