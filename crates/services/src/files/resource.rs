use super::resource_authorization::{ResourceAuthorizationError, ResourceCaller};
use super::resource_request::{ResourceInput, ResourceJob, failure, validate_url};
use super::resource_types::*;
use crate::LegacyWarning;
use indexmap::IndexSet;
use kehto_runtime::{
    ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler, ServiceRuntimeContext,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};

// Keep replay history independent of the number of active fetches.
const MAX_COMPLETED: usize = 1024;

// An executor can complete or drop a task. Closing its writer first makes
// either terminal state observable when an idle host wakes and drains.
struct Completion {
    sender: Option<SyncSender<Value>>,
    runtime: Option<ServiceRuntimeContext>,
    signal: ApprovalSignal,
}

impl Completion {
    fn send(self, value: Value) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(value);
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.sender.take();
        if !self.signal.aborted()
            && let Some(context) = &self.runtime
        {
            context.wake();
        }
    }
}

struct Pending {
    operation: String,
    signal: ApprovalSignal,
    result: Receiver<Value>,
    endpoint: Option<ServiceEndpoint>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}

#[derive(Default)]
struct Window {
    pending: BTreeMap<String, Pending>,
    completed: IndexSet<String>,
    revoked: Vec<(Option<ServiceEndpoint>, Value)>,
}

impl Window {
    fn remember(&mut self, id: &str) {
        self.completed.insert(id.into());
        if self.completed.len() > MAX_COMPLETED {
            self.completed.shift_remove_index(0);
        }
    }

    fn cancel(&mut self, id: &str) {
        if self.pending.remove(id).is_some() {
            self.remember(id);
        }
    }

    fn revoke(&mut self) {
        for (id, task) in std::mem::take(&mut self.pending) {
            if task.operation != "resource.info" {
                self.revoked.push((
                    task.endpoint.clone(),
                    failure(
                        &task.operation,
                        &id,
                        ResourceServiceError::new(
                            ResourceErrorCode::BlockedByPolicy,
                            "resource permission revoked",
                        ),
                    ),
                ));
            }
            self.remember(&id);
        }
    }

    fn drain(&mut self, mut send: impl FnMut(Option<&ServiceEndpoint>, Value)) {
        for (endpoint, value) in self.revoked.drain(..) {
            send(endpoint.as_ref(), value);
        }
        let mut finished = Vec::new();
        self.pending.retain(|id, pending| {
            let value = match pending.result.try_recv() {
                Ok(value) => value,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => failure(
                    &pending.operation,
                    id,
                    ResourceServiceError::new(
                        ResourceErrorCode::NetworkError,
                        "resource task unavailable",
                    ),
                ),
            };
            finished.push(id.clone());
            send(pending.endpoint.as_ref(), value);
            false
        });
        for id in finished {
            self.remember(&id);
        }
    }
}

/// Host-supplied resolution with one terminal envelope per live request.
pub struct ResourceService {
    options: ResourceServiceOptions,
    windows: BTreeMap<String, Window>,
    runtime: Option<ServiceRuntimeContext>,
    warning: Arc<Mutex<LegacyWarning>>,
}

/// Create a NAP-RESOURCE service. The host chooses how to resolve and classify
/// each URL. For network I/O use [`super::AuthorizeNetwork`] on each actual hop.
/// A web projection must deny direct network access before exposing this domain.
///
/// ```
/// use kehto_services::{ResourceResponse, ResourceServiceOptions, create_resource_service};
/// use kehto_runtime::ServiceHandler;
/// use serde_json::json;
///
/// let mut resources = create_resource_service(ResourceServiceOptions::new(|_, init| {
///     assert_eq!(init.window_id(), "view");
///     Ok(ResourceResponse::classified(b"hello", "text/plain"))
/// }));
/// resources.handle_message("view", &json!({
///    "type": "resource.bytes", "id": "r1", "url": "https://example.test/greeting"
/// }), &mut |reply| assert_eq!(reply["blob"], "aGVsbG8="));
/// ```
pub fn create_resource_service(options: ResourceServiceOptions) -> ResourceService {
    ResourceService {
        options,
        windows: BTreeMap::new(),
        runtime: None,
        warning: Arc::default(),
    }
}

impl ResourceService {
    /// Redirect the once-per-service host-only warning.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = Arc::new(Mutex::new(LegacyWarning::new().with_sink(sink)));
        self
    }

    /// Open a complete finite resource for host playback. This uses the same
    /// size, hash, classification and network gates as the resource.bytes
    /// request. It returns a reader without a base64 round trip.
    pub fn open_bytes(
        &self,
        window: &str,
        url: &str,
        signal: ApprovalSignal,
    ) -> Result<ResourceStream, ResourceServiceError> {
        self.playback_reader(window, url, signal, false)()
    }

    /// Open a classified stream for a host media adapter. Keep the supplied
    /// signal for the full playback lifetime and cancel it on revocation.
    pub fn open_stream(
        &self,
        window: &str,
        url: &str,
        signal: ApprovalSignal,
    ) -> Result<ResourceStream, ResourceServiceError> {
        self.playback_reader(window, url, signal, true)()
    }

    // Capture the original caller before dispatch. A worker that runs after
    // a window reload must never look up a replacement by window name.
    pub(crate) fn playback_reader(
        &self,
        window: &str,
        url: &str,
        signal: ApprovalSignal,
        stream: bool,
    ) -> impl FnOnce() -> Result<ResourceStream, ResourceServiceError> + Send + 'static + use<>
    {
        let job = ResourceJob {
            caller: ResourceCaller::new(
                window,
                self.runtime.as_ref(),
                self.warning.clone(),
                signal.clone(),
            ),
            info: self.options.resource_info.clone(),
            fetch: self.options.fetch.clone(),
        };
        let url = url.to_owned();
        let resolver = self.options.stream.clone();
        move || {
            if !stream {
                let (response, init) = job.open(&url, &job.limits()?)?;
                let bytes = std::io::Cursor::new(response.bytes);
                return Ok(
                    ResourceStream::new(response.mime, bytes, signal).with_authorization(init)
                );
            }
            validate_url(&url)?;
            let resolve = resolver.ok_or_else(|| {
                ResourceServiceError::new(
                    ResourceErrorCode::UnsupportedScheme,
                    "live media unavailable",
                )
            })?;
            let mut init = job.caller.begin(&url)?;
            let playback = resolve(&url, &mut init)?;
            if init.cancelled() {
                return Err(ResourceAuthorizationError::Denied.into());
            }
            Ok(playback.with_authorization(init))
        }
    }
}

impl ServiceHandler for ResourceService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("resource", "1.0.0")
    }

    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let Some(id) = msg["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let operation = msg["type"].as_str().unwrap_or_default();
        match operation {
            "resource.cancel" => {
                if let Some(state) = self.windows.get_mut(window) {
                    state.cancel(id);
                }
                return;
            }
            "resource.info" | "resource.bytes" | "resource.bytesMany" => {}
            _ => return,
        }
        let state = self.windows.entry(window.into()).or_default();
        if state.pending.contains_key(id) || state.completed.contains(id) {
            return;
        }
        if state.pending.len() >= self.options.max_in_flight {
            state.remember(id);
            send(failure(
                operation,
                id,
                ResourceServiceError::new(
                    ResourceErrorCode::QuotaExceeded,
                    "too many outstanding requests",
                ),
            ));
            return;
        }
        let input = match ResourceInput::from_message(operation, msg) {
            Ok(value) => value,
            Err(error) => {
                state.remember(id);
                send(failure(operation, id, error));
                return;
            }
        };
        let signal = ApprovalSignal::default();
        let job = ResourceJob {
            caller: ResourceCaller::new(
                window,
                self.runtime.as_ref(),
                self.warning.clone(),
                signal.clone(),
            ),
            info: self.options.resource_info.clone(),
            fetch: self.options.fetch.clone(),
        };
        if let Some(execute) = self.options.executor.as_mut() {
            let (tx, result) = sync_channel(1);
            let completion = Completion {
                sender: Some(tx),
                runtime: self.runtime.clone(),
                signal: signal.clone(),
            };
            let operation = operation.to_owned();
            let id = id.to_owned();
            state.pending.insert(
                id.clone(),
                Pending {
                    operation: operation.clone(),
                    signal,
                    result,
                    endpoint: self
                        .runtime
                        .as_ref()
                        .and_then(|runtime| runtime.endpoint(window)),
                },
            );
            execute(Box::new(move || {
                completion.send(job.run(&operation, &id, &input));
            }));
        } else {
            state.remember(id);
            send(job.run(operation, id, &input));
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for (window, state) in &mut self.windows {
            state.drain(|endpoint, value| {
                if let Some(target) = endpoint {
                    // A queued request-specific result is not an unsolicited push.
                    target.reply(value);
                } else {
                    send(window, value);
                }
            });
        }
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_permission_revoked(&mut self, window: &str) {
        if let Some(state) = self.windows.get_mut(window) {
            state.revoke();
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("resource:fetch")) {
            self.on_permission_revoked(window);
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.windows.remove(window);
    }

    fn on_unregistered(&mut self) {
        self.windows.clear();
        self.runtime = None;
    }
}
