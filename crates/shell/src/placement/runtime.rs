//! The native runtime thread and its ordered host-facing connection.

use super::channel::{Worker, deadline, milliseconds};
use super::failure::Observers;
use super::media::{self, MediaSender};
use super::service::ServiceHandle;
use super::state::State;
use super::{
    MediaPort, RuntimePlacement, RuntimeWorkerPersistErrorHandler, RuntimeWorkerPolicy,
    RuntimeWorkerStats, ServicePlacement, ServiceWorkerFailedHandler, ServiceWorkerOptions,
    ServiceWorkerStats, WorkerError, WorkerSetupContext, resolve_runtime_worker_policy,
    worker_placed_services,
};
use crate::{AdmissionRuntime, ShellRuntime};
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, ApprovalFailure, Delivery, DeliveryWaker,
    DocumentAdmissionTicket, Identity, PermissionAdmission, PermissionAdmissionRequest,
    PermissionPrincipal, Runtime, SessionEntry, SessionToken,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

/// Setup resources, including a media inbox owned by the runtime thread.
pub type RuntimeWorkerSetupContext = WorkerSetupContext;

/// Configure the runtime on its owning thread before exposing any registrations.
pub type RuntimeWorkerSetupFunction =
    Box<dyn FnOnce(&mut Runtime, RuntimeWorkerSetupContext) -> Result<(), String> + Send>;

/// Options for a native runtime worker. Existing services keep their placement.
#[derive(Default)]
pub struct RuntimeWorkerOptions {
    /// Deadline and route limits. The worker applies the public policy ceilings.
    pub policy: RuntimeWorkerPolicy,
    /// When enabled, collect inbound request replies via `drain_deliveries`.
    /// Registration and grant checks still require an acknowledgement.
    pub deferred_replies: bool,
    /// Override the runtime's wake callback for worker queues. Schedule a
    /// later drain without re-entering the worker from this callback.
    pub on_deliveries_pending: Option<DeliveryWaker>,
    /// Report every failed state or snapshot write, including orderly shutdown
    /// writes. The default warns once per runtime worker without record data.
    /// Queue host work and return promptly. Never re-enter this worker.
    pub on_persist_error: Option<RuntimeWorkerPersistErrorHandler>,
    /// Report a dedicated service's setup or link failure once. The default
    /// warns once per failed service. This may run on the service's thread.
    /// Use a host channel to schedule UI updates or recovery.
    pub on_service_worker_failed: Option<ServiceWorkerFailedHandler>,
    /// Host setup callback. Captured adapters must be safe to move between threads.
    pub setup: Option<RuntimeWorkerSetupFunction>,
    /// Overrides by the exact registered name. A missing entry means `Runtime`.
    pub service_placement: BTreeMap<String, ServicePlacement>,
    /// Factories used for names explicitly marked `Worker`.
    pub service_workers: BTreeMap<String, ServiceWorkerOptions>,
}

impl RuntimeWorkerOptions {
    /// Choose worker placement and supply the matching factory in one operation.
    pub fn with_service(mut self, name: impl Into<String>, options: ServiceWorkerOptions) -> Self {
        let name = name.into();
        self.service_placement
            .insert(name.clone(), ServicePlacement::Worker);
        self.service_workers.insert(name, options);
        self
    }
}

/// A host-owned connection to one runtime thread. The private mailbox carries
/// typed, session-bound calls. It is never exposed to applet JavaScript.
///
/// Runtime and service callbacks already executing at shutdown must cooperate
/// with cancellation. Closing the link immediately rejects any later work.
pub struct RuntimeWorker {
    worker: Worker<State>,
    observers: Observers,
    policy: RuntimeWorkerPolicy,
    deferred_replies: bool,
    services: BTreeMap<String, ServiceHandle>,
    media: MediaSender,
}

/// Move a runtime onto a native host thread. Each configured service gets its
/// own ordered, bounded channel. A setup error prevents the bridge from starting.
///
/// ```
/// use kehto_runtime::Runtime;
/// use kehto_shell::{RuntimeWorkerOptions, create_shell_bridge, start_runtime_worker};
/// let worker = start_runtime_worker(Runtime::default(), RuntimeWorkerOptions::default())?;
/// let bridge = create_shell_bridge(worker);
/// assert!(bridge.get_runtime_worker_stats().is_some());
/// # Ok::<(), kehto_shell::WorkerError>(())
/// ```
pub fn start_runtime_worker(
    mut runtime: Runtime,
    options: RuntimeWorkerOptions,
) -> Result<RuntimeWorker, WorkerError> {
    let RuntimeWorkerOptions {
        policy,
        deferred_replies,
        on_deliveries_pending,
        on_persist_error,
        on_service_worker_failed,
        setup,
        service_placement,
        mut service_workers,
    } = options;
    worker_placed_services(
        &runtime.list_services(),
        &service_placement,
        &service_workers,
        true,
    )?;
    let observers = Observers::new(&mut runtime, on_persist_error, on_service_worker_failed);
    let host = observers.clone();
    let policy = resolve_runtime_worker_policy(policy);
    let waker = on_deliveries_pending.or_else(|| runtime.delivery_waker());
    let service_waker = waker.clone();
    let (context, media) = WorkerSetupContext::channel("runtime", policy);
    let (worker, services) = Worker::start(
        "kehto-runtime",
        deadline(policy.service_start_timeout_ms),
        State::pending_retry,
        move |monitor| {
            if let Some(setup) = setup {
                setup(&mut runtime, context).map_err(WorkerError::SetupFailed)?;
            }
            if runtime.is_destroyed() {
                return Err(WorkerError::Unavailable);
            }
            // The setup hook may itself have registered services. Validate the
            // complete registry again before invoking the first service factory.
            let names = worker_placed_services(
                &runtime.list_services(),
                &service_placement,
                &service_workers,
                true,
            )?;
            let mut handles = BTreeMap::new();
            for name in names {
                monitor.ensure_available()?;
                let mut options = service_workers
                    .remove(&name)
                    .expect("validated service worker");
                if options.on_deliveries_pending.is_none() {
                    options.on_deliveries_pending = service_waker.clone();
                }
                let handle =
                    super::service::register(&mut runtime, &name, options, policy, &host, &monitor)
                        .inspect_err(|error| {
                            if monitor.available() {
                                host.setup_failed(&name, error);
                            }
                        })?;
                handles.insert(name, handle);
            }
            Ok((State::new(runtime, monitor), handles))
        },
    )
    .inspect_err(|_| observers.close())?;
    worker.monitor.set_waker(waker);
    Ok(RuntimeWorker {
        worker,
        observers,
        policy,
        deferred_replies,
        services,
        media,
    })
}

impl RuntimeWorker {
    fn exchange<R: Send + 'static>(
        &self,
        timeout: Option<Duration>,
        job: impl FnOnce(&mut State) -> R + Send + 'static,
    ) -> Result<R, WorkerError> {
        self.worker
            .call(timeout, job)
            .inspect_err(|_| self.terminate())
    }

    fn request<R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut State) -> R + Send + 'static,
    ) -> Result<R, WorkerError> {
        self.exchange(deadline(self.policy.rpc_timeout_ms), job)
    }

    /// Run a trusted host policy update in order with all preceding requests.
    /// Drain earlier deferred responses first if needed. A transition discards
    /// queued inputs and deferred replies from the previous host state.
    pub fn sync_host_state<R: Send + 'static>(
        &self,
        update: impl FnOnce(&mut Runtime) -> R + Send + 'static,
    ) -> Result<R, WorkerError> {
        let monitor = self.worker.monitor.clone();
        let observers = self.observers.clone();
        self.request(move |state| {
            state.reset();
            let result = update(&mut state.runtime);
            if state.runtime.is_destroyed() {
                observers.close();
                monitor.stop(None);
            }
            result
        })
    }

    /// Submit without waiting for the runtime. Collect replies on the next
    /// `drain_deliveries`. A full mailbox closes the link to prevent partial
    /// delivery of an ordered stream. When a policy check is busy, the worker
    /// retries the original input in order and wakes the host on progress.
    pub fn submit(&self, token: &SessionToken, message: &Value) -> Result<(), WorkerError> {
        let token = token.clone();
        let message = message.clone();
        self.worker
            .post(move |state| state.submit(token, message))
            .inspect_err(|_| self.terminate())
    }

    /// Collect authenticated windows with recent traffic, at most once per
    /// configured interval. The browser parent still checks each port's origin.
    pub fn drain_activity(&self) -> Result<Vec<String>, WorkerError> {
        let interval = milliseconds(self.policy.activity_interval_ms);
        self.request(move |state| state.drain_activity(interval))
    }

    /// Time spent processing calls in this worker, or `None` if disconnected.
    pub fn get_runtime_worker_stats(&self) -> Option<RuntimeWorkerStats> {
        self.is_available().then(|| self.worker.monitor.stats())
    }

    /// Snapshots for the dedicated services whose links are still live.
    pub fn get_service_worker_stats(&self) -> BTreeMap<String, ServiceWorkerStats> {
        self.services
            .iter()
            .filter(|(_, handle)| self.is_available() && handle.available())
            .map(|(name, handle)| (name.clone(), handle.stats()))
            .collect()
    }

    /// Transfer a named host media channel to `"runtime"` or a dedicated service.
    pub fn attach_media_port(
        &self,
        target: &str,
        name: impl Into<String>,
        port: MediaPort,
    ) -> Result<(), WorkerError> {
        if !self.is_available() {
            return Err(WorkerError::Unavailable);
        }
        if target == "runtime" {
            return media::attach(&self.media, name.into(), port);
        }
        let service = self
            .services
            .get(target)
            .ok_or_else(|| WorkerError::UnknownTarget(target.into()))?;
        if !service.available() {
            return Err(WorkerError::Unavailable);
        }
        service.attach(name.into(), port)
    }

    /// False after a failed exchange, explicit termination or shutdown.
    pub fn is_available(&self) -> bool {
        self.worker.monitor.available()
    }

    /// Disconnect immediately. Queued work will be skipped.
    pub fn terminate(&self) {
        self.observers.close();
        self.worker.terminate(None);
        for service in self.services.values() {
            service.detach();
        }
    }
}

impl ShellRuntime for RuntimeWorker {
    fn runtime_placement(&self) -> RuntimePlacement {
        RuntimePlacement::Worker
    }

    fn is_available(&self) -> bool {
        Self::is_available(self)
    }

    fn has_permissions(&self) -> bool {
        self.request(|s| s.runtime.has_permissions())
            .unwrap_or(true)
    }

    fn prepare_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission> {
        let id = window_id.to_owned();
        let request = request.clone();
        let identity = identity.clone();
        self.request(move |s| {
            ShellRuntime::prepare_admission(&mut s.runtime, &id, &identity, principal, &request)
        })
        .ok()
        .flatten()
    }

    fn check_admission(
        &mut self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> Result<bool, ApprovalFailure> {
        let id = window_id.to_owned();
        let principal = principal.clone();
        let admission = admission.clone();
        self.request(move |s| s.runtime.check_admission(&id, &principal, &admission))
            .unwrap_or(Err(ApprovalFailure::Unavailable))
    }

    fn cancel_admission(&mut self, window_id: &str, admission: &PermissionAdmission) {
        let id = window_id.to_owned();
        let admission = admission.clone();
        let _ = self.request(move |s| s.runtime.cancel_admission(&id, &admission));
    }

    fn register_admitted_session(
        &mut self,
        entry: SessionEntry,
        admission: &PermissionAdmission,
    ) -> Option<SessionToken> {
        let admission = admission.clone();
        self.request(move |s| s.runtime.register_admitted_session(entry, &admission))
            .ok()
            .flatten()
    }

    fn register_session(&mut self, entry: SessionEntry) -> Option<SessionToken> {
        self.request(move |s| ShellRuntime::register_session(&mut s.runtime, entry))
            .ok()
            .flatten()
    }

    fn try_handle_bound_message(
        &mut self,
        token: &SessionToken,
        message: &Value,
    ) -> Result<Vec<Delivery>, ApprovalFailure> {
        if self.deferred_replies {
            self.submit(token, message)
                .map_err(|_| ApprovalFailure::Unavailable)?;
            return Ok(Vec::new());
        }
        let token = token.clone();
        let message = message.clone();
        self.request(move |s| s.dispatch(&token, &message))
            .map_err(|_| ApprovalFailure::Unavailable)?
    }

    fn is_current(&self, token: &SessionToken) -> bool {
        let token = token.clone();
        self.request(move |s| s.runtime.is_current(&token))
            .unwrap_or(false)
    }

    fn is_live(&self, token: &SessionToken) -> bool {
        let token = token.clone();
        self.request(move |s| s.runtime.is_live(&token))
            .unwrap_or(false)
    }

    fn destroy_bound_window(&mut self, token: &SessionToken) -> bool {
        let token = token.clone();
        self.exchange(
            Some(milliseconds(self.policy.revoke_deadline_ms)),
            move |s| s.retire(&token),
        )
        .unwrap_or(false)
    }

    fn list_services(&self) -> Vec<String> {
        self.request(|s| s.runtime.list_services())
            .unwrap_or_default()
    }

    fn is_blocked(&self, identity: &Identity) -> bool {
        let identity = identity.clone();
        self.request(move |s| s.runtime.is_blocked(&identity))
            .unwrap_or(true)
    }

    fn drain_deliveries(&mut self) -> Vec<Delivery> {
        self.request(State::drain).unwrap_or_default()
    }

    fn send_to_eligible_napplet(&mut self, window_id: &str, message: &Value) -> Option<Delivery> {
        let window = window_id.to_owned();
        let message = message.clone();
        self.request(move |s| s.runtime.send_to_eligible_napplet(&window, &message))
            .ok()
            .flatten()
    }

    fn inject_event(&mut self, topic: &str, payload: &Value) -> Vec<Delivery> {
        let topic = topic.to_owned();
        let payload = payload.clone();
        self.request(move |s| s.runtime.inject_event(&topic, &payload))
            .unwrap_or_default()
    }

    fn destroy(&mut self) {
        let _ = self.exchange(Some(milliseconds(self.policy.revoke_deadline_ms)), |s| {
            s.runtime.destroy()
        });
        self.terminate();
    }
}

impl Drop for RuntimeWorker {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl AdmissionRuntime for RuntimeWorker {
    fn begin_document_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        let id = window_id.to_owned();
        let identity = identity.clone();
        let request = request.clone();
        self.request(move |s| {
            s.runtime
                .begin_document_admission(&id, &identity, principal, &request)
        })
        .ok()
        .flatten()
    }

    fn poll_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        self.request(move |s| s.runtime.poll_document_admission(ticket))
            .ok()
            .flatten()
    }

    fn answer_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
        answer: ApprovalAnswer,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        self.request(move |s| s.runtime.answer_document_admission(ticket, answer))
            .ok()
            .flatten()
    }
}

impl crate::FlowRuntime for RuntimeWorker {
    fn apply_flow(
        &mut self,
        token: &SessionToken,
        id: &str,
        command: crate::FlowCommand,
    ) -> crate::FlowDecision {
        let token = token.clone();
        let id = id.to_owned();
        self.request(move |s| s.runtime.flow_command(&token, &id, command))
            .unwrap_or(crate::FlowDecision::Refused)
    }
}
