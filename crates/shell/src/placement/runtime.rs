//! The native runtime thread and its ordered host-facing connection.

use super::channel::{LINK_CAPACITY, Worker, deadline, milliseconds};
use super::media::{self, MediaSender};
use super::service::ServiceHandle;
use super::{
    MediaPort, RuntimePlacement, RuntimeWorkerPolicy, RuntimeWorkerStats, ServicePlacement,
    ServiceWorkerOptions, ServiceWorkerStats, WorkerError, WorkerSetupContext,
    resolve_runtime_worker_policy, start_service_worker, worker_placed_services,
};
use crate::{AdmissionRuntime, ShellRuntime};
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, Delivery, DocumentAdmissionTicket, Identity,
    PermissionAdmission, PermissionAdmissionRequest, PermissionPrincipal, Runtime, SessionEntry,
    SessionToken,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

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

struct State {
    runtime: Runtime,
    deferred: Vec<Delivery>,
    active: BTreeMap<String, SessionToken>,
    first_activity: Option<Instant>,
}

impl State {
    fn dispatch(&mut self, token: SessionToken, message: Value) -> Vec<Delivery> {
        if !self.runtime.is_current(&token) {
            return Vec::new();
        }
        self.first_activity.get_or_insert_with(Instant::now);
        self.active.insert(token.window_id().into(), token.clone());
        self.runtime.handle_bound_message(&token, &message)
    }

    fn drain(&mut self) -> Vec<Delivery> {
        let mut pending = std::mem::take(&mut self.deferred);
        let fresh = self.runtime.drain_deliveries();
        pending.retain(|delivery| self.runtime.is_current(&delivery.token));
        pending.extend(fresh);
        pending
    }

    fn drain_activity(&mut self, interval: Duration) -> Vec<String> {
        if self
            .first_activity
            .is_none_or(|first| first.elapsed() < interval)
        {
            return Vec::new();
        }
        self.first_activity = None;
        std::mem::take(&mut self.active)
            .into_iter()
            .filter_map(|(id, token)| self.runtime.is_current(&token).then_some(id))
            .collect()
    }

    fn retire(&mut self, token: &SessionToken) -> bool {
        if !self.runtime.destroy_bound_window(token) {
            return false;
        }
        self.deferred.retain(|delivery| &delivery.token != token);
        self.active.remove(token.window_id());
        true
    }
}

/// A host-owned connection to one runtime thread. The private mailbox carries
/// typed, session-bound calls. It is never exposed to applet JavaScript.
///
/// Runtime and service callbacks already executing at shutdown must cooperate
/// with cancellation. Closing the link immediately rejects any later work.
pub struct RuntimeWorker {
    worker: Worker<State>,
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
    let policy = resolve_runtime_worker_policy(policy);
    let (context, media) = WorkerSetupContext::channel("runtime", policy);
    let (worker, services) = Worker::start(
        "kehto-runtime",
        deadline(policy.service_start_timeout_ms),
        move || {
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
                let options = service_workers
                    .remove(&name)
                    .expect("validated service worker");
                let service = start_service_worker(&name, options, policy)?;
                let handle = service.handle.clone();
                runtime.register_service(&name, service);
                if !handle.available() {
                    return Err(WorkerError::SetupFailed(format!(
                        "{name} registration failed"
                    )));
                }
                handles.insert(name, handle);
            }
            Ok((
                State {
                    runtime,
                    deferred: Vec::new(),
                    active: BTreeMap::new(),
                    first_activity: None,
                },
                handles,
            ))
        },
    )?;
    Ok(RuntimeWorker {
        worker,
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
    /// undelivered responses authorized under the previous host state.
    pub fn sync_host_state<R: Send + 'static>(
        &self,
        update: impl FnOnce(&mut Runtime) -> R + Send + 'static,
    ) -> Result<R, WorkerError> {
        let monitor = self.worker.monitor.clone();
        self.request(move |state| {
            state.deferred.clear();
            let result = update(&mut state.runtime);
            if state.runtime.is_destroyed() {
                monitor.stop();
            }
            result
        })
    }

    /// Submit without waiting for the runtime. Collect replies on the next
    /// `drain_deliveries`. A full mailbox closes the link to prevent partial
    /// delivery of an ordered stream.
    pub fn submit(&self, token: &SessionToken, message: &Value) -> Result<(), WorkerError> {
        let token = token.clone();
        let message = message.clone();
        let monitor = self.worker.monitor.clone();
        self.worker
            .post(move |state| {
                let replies = state.dispatch(token, message);
                if state.deferred.len() + replies.len() > LINK_CAPACITY {
                    monitor.stop();
                    return;
                }
                state.deferred.extend(replies);
            })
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
        self.worker.terminate();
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

    fn is_admission_current(
        &mut self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> bool {
        let id = window_id.to_owned();
        let principal = principal.clone();
        let admission = admission.clone();
        self.request(move |s| {
            ShellRuntime::is_admission_current(&mut s.runtime, &id, &principal, &admission)
        })
        .unwrap_or(false)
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

    fn handle_bound_message(&mut self, token: &SessionToken, message: &Value) -> Vec<Delivery> {
        if self.deferred_replies {
            let _ = self.submit(token, message);
            return Vec::new();
        }
        let token = token.clone();
        let message = message.clone();
        self.request(move |s| s.dispatch(token, message))
            .unwrap_or_default()
    }

    fn is_current(&self, token: &SessionToken) -> bool {
        let token = token.clone();
        self.request(move |s| s.runtime.is_current(&token))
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
