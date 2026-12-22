//! NAP-COUNT #69 at 9353a0c. Counts aggregate OR filters without returning events.

use std::{
    collections::BTreeMap,
    sync::mpsc::{Receiver, TryRecvError},
};

use kehto_runtime::{
    ApprovalFailure, ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler,
    ServiceRuntimeContext,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::network_requirements;
use crate::{LegacyWarning, approval_failure, is_approval_denial};

const LEGACY: &str = "[FW-COUNT-LEGACY-001] Configure RuntimeAdapter.permissions for scoped count approvals. Host-only execution is deprecated. Warns once per service instance.";
const UNAVAILABLE: &str = "count-unavailable";

/// Explicit count policy. Asking for an HLL does not enable estimated counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CountOptions {
    /// Allow estimates when an exact answer is unavailable.
    pub approximate: bool,
    /// Ask for an optional NIP-45 HyperLogLog value.
    pub hll: bool,
}

/// Validated input to the host's NIP-45 or local count provider.
pub struct CountRequest<'a> {
    /// NIP-01 filters, aggregated with OR semantics.
    pub filters: &'a [Value],
    /// Count policy supplied by the applet.
    pub options: CountOptions,
    /// Authenticated caller identifier.
    pub window_id: &'a str,
    /// Destinations selected by the host. Empty during planning and for local work.
    pub relays: &'a [String],
    /// Present at execution. Deferred backends must stop when this is cancelled.
    pub signal: Option<&'a ApprovalSignal>,
}

/// An exclusive count response. Neither variant can carry raw events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountResult {
    /// A valid count. Zero is a successful result.
    Success {
        /// Aggregated count across the filters.
        count: u64,
        /// True for estimates.
        approximate: bool,
        /// Optional 512-character hex NIP-45 HLL.
        hll: Option<String>,
        /// Relays that answered, when disclosing them is safe.
        relays: Vec<String>,
    },
    /// A refusal or failure, with no count metadata.
    Failure {
        /// NAP-COUNT error code.
        error: String,
        /// Optional explanation safe to expose to an applet.
        reason: Option<String>,
    },
}

impl From<u64> for CountResult {
    fn from(count: u64) -> Self {
        Self::Success {
            count,
            approximate: false,
            hll: None,
            relays: Vec::new(),
        }
    }
}

/// A synchronous count or one response from an asynchronous host operation.
pub enum CountTask {
    /// Return the count in this dispatch.
    Ready(CountResult),
    /// Poll the host's channel during [`ServiceHandler::drain_messages`].
    Pending(Receiver<CountResult>),
}

impl From<u64> for CountTask {
    fn from(count: u64) -> Self {
        Self::Ready(count.into())
    }
}

/// Counting backend. Never fall back to downloading event payloads.
pub trait CountServiceOptions: Send {
    /// Plan remote destinations before approval. Omit for local counts.
    fn plan_count(&mut self, _request: &CountRequest<'_>) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Count only on the approved relays. Return a public explanation on failure.
    fn count(&mut self, request: &CountRequest<'_>) -> Result<CountTask, String>;

    /// Refuse unsupported filters before discovery or approval.
    fn is_filter_supported(&self, _filter: &Value, _index: usize) -> Result<(), String> {
        Ok(())
    }

    /// Maximum OR filters per request. Defaults to the web package's 16.
    fn max_filters(&self) -> usize {
        16
    }
}

impl<F> CountServiceOptions for F
where
    F: FnMut(&CountRequest<'_>) -> Result<CountTask, String> + Send,
{
    fn count(&mut self, request: &CountRequest<'_>) -> Result<CountTask, String> {
        self(request)
    }
}

struct PendingCount {
    endpoint: Option<ServiceEndpoint>,
    receiver: Receiver<CountResult>,
    signal: ApprovalSignal,
    options: CountOptions,
}

impl Drop for PendingCount {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}

/// Runtime service for `count.query`. Hosts own selection, aggregation and caching.
pub struct CountService {
    backend: Box<dyn CountServiceOptions>,
    runtime: Option<ServiceRuntimeContext>,
    pending: BTreeMap<(String, String), PendingCount>,
    warning: LegacyWarning,
}

/// Create a service backed by a host count provider or a closure.
///
/// ```
/// use kehto_services::{CountRequest, create_count_service};
/// use kehto_runtime::ServiceHandler;
/// use serde_json::json;
/// let mut count = create_count_service(|_: &CountRequest<'_>| Ok(0_u64.into()));
/// let request = json!({"type":"count.query","id":"c","filters":[{"kinds":[7]}]});
/// count.handle_message("feed", &request, &mut |result| assert_eq!(result["count"], 0));
/// ```
pub fn create_count_service(options: impl CountServiceOptions + 'static) -> CountService {
    CountService {
        backend: Box::new(options),
        runtime: None,
        pending: BTreeMap::new(),
        warning: LegacyWarning::new(),
    }
}

fn valid_filter(filter: &Value) -> bool {
    filter.as_object().is_some_and(|fields| {
        fields.iter().all(|(name, value)| match name.as_str() {
            "since" | "until" | "limit" => value.is_u64(),
            "kinds" => value
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_u64)),
            "ids" | "authors" => nonempty_text_list(value),
            tag => {
                matches!(tag.as_bytes(), [b'#', b'a'..=b'z' | b'A'..=b'Z'])
                    && nonempty_text_list(value)
            }
        })
    })
}

fn nonempty_text_list(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string))
}

fn failure(error: &str, reason: impl Into<String>) -> CountResult {
    let reason = reason.into();
    CountResult::Failure {
        error: error.to_owned(),
        reason: (!reason.is_empty()).then_some(reason),
    }
}

fn approval_error(status: ApprovalFailure) -> CountResult {
    if is_approval_denial(status) {
        failure("policy-denied", "")
    } else {
        failure(UNAVAILABLE, approval_failure(status, "policy-denied"))
    }
}

fn result(id: &str, options: CountOptions, value: CountResult) -> Value {
    let mut reply = json!({"type":"count.query.result","id":id});
    match value {
        CountResult::Success {
            count,
            approximate,
            hll,
            relays,
        } => {
            if approximate && !options.approximate {
                reply["ok"] = json!(false);
                reply["error"] = json!("exact-count-unavailable");
                return reply;
            }
            reply["ok"] = json!(true);
            reply["count"] = json!(count);
            reply["approximate"] = json!(approximate);
            // NIP-45 HLL encoding uses 256 one-byte registers as hex.
            if let Some(hll) = hll.filter(|s| {
                options.hll && s.len() == 512 && s.bytes().all(|b| b.is_ascii_hexdigit())
            }) {
                reply["hll"] = Value::String(hll);
            }
            if !relays.is_empty() {
                reply["relays"] = json!(relays);
            }
        }
        CountResult::Failure { error, reason } => {
            reply["ok"] = json!(false);
            reply["error"] = if error.is_empty() {
                json!(UNAVAILABLE)
            } else {
                Value::String(error)
            };
            if let Some(reason) = reason {
                reply["reason"] = Value::String(reason);
            }
        }
    }
    reply
}

impl CountService {
    /// Capture the once-per-service host-only migration warning.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = self.warning.with_sink(sink);
        self
    }

    fn validate<'a>(
        &self,
        window_id: &'a str,
        message: &'a Value,
    ) -> Result<CountRequest<'a>, CountResult> {
        let filters = message["filters"]
            .as_array()
            .filter(|a| !a.is_empty() && a.iter().all(valid_filter))
            .ok_or_else(|| {
                failure(
                    "invalid-filter",
                    "count.query requires a non-empty filters array",
                )
            })?;
        let limit = self.backend.max_filters();
        if filters.len() > limit {
            return Err(failure(
                "too-expensive",
                format!("count.query accepts at most {limit} filters"),
            ));
        }
        for (index, filter) in filters.iter().enumerate() {
            self.backend
                .is_filter_supported(filter, index)
                .map_err(|why| failure("unsupported-filter", why))?;
        }
        let options = match message.get("options") {
            None => CountOptions::default(),
            Some(value) => value
                .as_object()
                .and_then(|_| serde_json::from_value(value.clone()).ok())
                .ok_or_else(|| {
                    failure(
                        "invalid-filter",
                        "count.query options must be an object with boolean flags",
                    )
                })?,
        };
        Ok(CountRequest {
            filters,
            options,
            window_id,
            relays: &[],
            signal: None,
        })
    }

    fn authorize(
        &mut self,
        window_id: &str,
        relays: &[String],
    ) -> Result<ApprovalSignal, CountResult> {
        let Some((runtime, limit)) = self
            .runtime
            .as_ref()
            .and_then(|ctx| ctx.max_permission_requirements().map(|limit| (ctx, limit)))
        else {
            self.warning.warn_once(LEGACY);
            return Ok(ApprovalSignal::default());
        };
        let requirements = network_requirements("count", "count.query", relays)
            .map_err(|why| failure(UNAVAILABLE, why))?;
        if requirements.len() > limit {
            return Err(failure("too-expensive", "too many relays for one approval"));
        }
        runtime
            .authorize_with_signal(window_id, "count.query", &requirements)
            .map_err(approval_error)
    }

    fn start(
        &mut self,
        id: &str,
        window_id: &str,
        message: &Value,
    ) -> Result<Option<Value>, CountResult> {
        let key = (window_id.to_owned(), id.to_owned());
        self.pending.remove(&key);
        let request = self.validate(window_id, message)?;
        let relays = self
            .backend
            .plan_count(&request)
            .map_err(|e| failure(UNAVAILABLE, e))?;
        let signal = self.authorize(window_id, &relays)?;
        let options = request.options;
        let execution = CountRequest {
            relays: &relays,
            signal: Some(&signal),
            ..request
        };
        let task = self
            .backend
            .count(&execution)
            .map_err(|e| failure(UNAVAILABLE, e))?;
        if signal.aborted() {
            return Ok(None);
        }
        match task {
            CountTask::Ready(answer) => Ok(Some(result(id, options, answer))),
            CountTask::Pending(receiver) => {
                self.pending.insert(
                    key,
                    PendingCount {
                        endpoint: self
                            .runtime
                            .as_ref()
                            .and_then(|ctx| ctx.endpoint(window_id)),
                        receiver,
                        signal,
                        options,
                    },
                );
                Ok(None)
            }
        }
    }
}

impl ServiceHandler for CountService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("count", "1.0.0")
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] != "count.query" {
            return;
        }
        let id = message["id"].as_str().unwrap_or_default();
        match self.start(id, window_id, message) {
            Ok(Some(reply)) => send(reply),
            Err(error) => send(result(id, CountOptions::default(), error)),
            Ok(None) => {}
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.pending.retain(|(window, id), pending| {
            if pending.signal.aborted() {
                return false;
            }
            let answer = match pending.receiver.try_recv() {
                Ok(value) => value,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => failure(UNAVAILABLE, "count backend failed"),
            };
            let reply = result(id, pending.options, answer);
            if let Some(endpoint) = &pending.endpoint {
                endpoint.reply(reply);
            } else {
                send(window, reply);
            }
            false
        });
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.pending.clear();
        self.runtime = None;
    }

    fn on_window_destroyed(&mut self, window_id: &str) {
        self.pending.retain(|(id, _), _| id != window_id);
    }

    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("relay:read")) {
            self.on_window_destroyed(window_id);
        }
    }
}
