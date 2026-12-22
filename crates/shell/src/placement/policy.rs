use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where a shell runs its protocol kernel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimePlacement {
    /// Run on the caller's thread.
    #[default]
    Main,
    /// Run on a dedicated host thread.
    Worker,
}

/// Whether to give one registered service its own ordered channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServicePlacement {
    /// Keep the service in the runtime.
    #[default]
    Runtime,
    /// Start it on a separate thread.
    Worker,
}

impl TryFrom<&str> for ServicePlacement {
    type Error = WorkerError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "runtime" => Ok(Self::Runtime),
            "worker" => Ok(Self::Worker),
            _ => Err(WorkerError::InvalidPlacement(value.into())),
        }
    }
}

/// A placement, startup or link error. These failures never grant access.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorkerError {
    /// A service placement setting has an unknown value.
    #[error("[KEHTO_SERVICE_PLACEMENT_INVALID] expected runtime or worker, got {0}")]
    InvalidPlacement(String),
    /// A dedicated service needs the runtime forwarding link.
    #[error("[KEHTO_SERVICE_PLACEMENT_REQUIRES_WORKER] {0} needs runtime placement worker")]
    RequiresWorker(String),
    /// No worker factory was supplied for this name.
    #[error("[KEHTO_SERVICE_WORKER_MODULE_MISSING] missing worker setup for {0}")]
    MissingWorker(String),
    /// The host registered the same name twice.
    #[error("[KEHTO_SERVICE_PLACEMENT_CONFLICT] service {0} is already registered")]
    Conflict(String),
    /// Service construction failed in its worker.
    #[error("[KEHTO_SERVICE_WORKER_FAILED] {0}")]
    SetupFailed(String),
    /// In-thread hosts already own the media path.
    #[error("[KEHTO_MEDIA_PORT_REQUIRES_WORKER] attach_media_port needs worker placement")]
    MediaRequiresWorker,
    /// The destination is absent.
    #[error("[KEHTO_MEDIA_PORT_TARGET] no worker for {0}")]
    UnknownTarget(String),
    /// The thread has stopped accepting work.
    #[error("[KEHTO_RUNTIME_WORKER_FAILED] worker unavailable")]
    Unavailable,
    /// The worker's input queue is at capacity.
    #[error("worker queue is full")]
    QueueFull,
    /// A call did not complete before its deadline.
    #[error("worker timed out after {0} ms")]
    Timeout(u64),
}

/// Stable warning on reaching the per-service request limit.
pub const SERVICE_ROUTES_EVICTED_WARNING_ID: &str = "KEHTO_SERVICE_WORKER_ROUTES_EVICTED";
/// Stable warning on failure of a dedicated service thread.
pub const SERVICE_WORKER_FAILED_WARNING_ID: &str = "KEHTO_SERVICE_WORKER_FAILED";

/// Effective limits for a runtime worker and all of its service workers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RuntimeWorkerPolicy {
    /// Timeout for a host call. Zero disables the timeout.
    pub rpc_timeout_ms: f64,
    /// Maximum wait for a window's revocation acknowledgement.
    pub revoke_deadline_ms: f64,
    /// Minimum gap between batches of active window identifiers.
    pub activity_interval_ms: f64,
    /// Timeout when waiting for a service worker to initialize.
    pub service_start_timeout_ms: f64,
    /// Timeout when planning a relay operation in a service worker.
    pub service_plan_timeout_ms: f64,
    /// Maximum ordinary reply routes per service. Live subscriptions have their own lifetime.
    pub max_pending_service_requests: usize,
}

/// Default timing and capacity limits shared with the web implementation.
pub const DEFAULT_RUNTIME_WORKER_POLICY: RuntimeWorkerPolicy = RuntimeWorkerPolicy {
    rpc_timeout_ms: 60_000.0,
    revoke_deadline_ms: 2_000.0,
    activity_interval_ms: 16.0,
    service_start_timeout_ms: 10_000.0,
    service_plan_timeout_ms: 10_000.0,
    max_pending_service_requests: 4_096,
};

/// Hard upper bounds on host-supplied timing and capacity limits.
pub const RUNTIME_WORKER_POLICY_CEILINGS: RuntimeWorkerPolicy = RuntimeWorkerPolicy {
    rpc_timeout_ms: 600_000.0,
    revoke_deadline_ms: 30_000.0,
    activity_interval_ms: 1_000.0,
    service_start_timeout_ms: 60_000.0,
    service_plan_timeout_ms: 120_000.0,
    max_pending_service_requests: 65_536,
};

impl Default for RuntimeWorkerPolicy {
    fn default() -> Self {
        DEFAULT_RUNTIME_WORKER_POLICY
    }
}

/// Fractional input values from web-compatible host configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RuntimeWorkerPolicyOverrides {
    /// Optional RPC deadline in milliseconds.
    pub rpc_timeout_ms: Option<f64>,
    /// Optional revocation deadline in milliseconds.
    pub revoke_deadline_ms: Option<f64>,
    /// Optional activity batch interval in milliseconds.
    pub activity_interval_ms: Option<f64>,
    /// Optional service startup deadline in milliseconds.
    pub service_start_timeout_ms: Option<f64>,
    /// Optional relay planning deadline in milliseconds.
    pub service_plan_timeout_ms: Option<f64>,
    /// Optional route limit, rounded down to an integer.
    pub max_pending_service_requests: Option<f64>,
}

impl From<RuntimeWorkerPolicy> for RuntimeWorkerPolicyOverrides {
    fn from(policy: RuntimeWorkerPolicy) -> Self {
        Self {
            rpc_timeout_ms: Some(policy.rpc_timeout_ms),
            revoke_deadline_ms: Some(policy.revoke_deadline_ms),
            activity_interval_ms: Some(policy.activity_interval_ms),
            service_start_timeout_ms: Some(policy.service_start_timeout_ms),
            service_plan_timeout_ms: Some(policy.service_plan_timeout_ms),
            max_pending_service_requests: Some(policy.max_pending_service_requests as f64),
        }
    }
}

/// Resolve optional settings and clamp them to the same ceilings as Kehto web.
/// Nonfinite values take the default. At least one ordinary reply route is retained.
///
/// ```
/// use kehto_shell::{RuntimeWorkerPolicyOverrides, resolve_runtime_worker_policy};
/// let policy = resolve_runtime_worker_policy(RuntimeWorkerPolicyOverrides {
///     rpc_timeout_ms: Some(5_000.0),
///     ..Default::default()
/// });
/// assert_eq!(policy.rpc_timeout_ms, 5_000.0);
/// ```
pub fn resolve_runtime_worker_policy(
    settings: impl Into<RuntimeWorkerPolicyOverrides>,
) -> RuntimeWorkerPolicy {
    let values = settings.into();
    let default = DEFAULT_RUNTIME_WORKER_POLICY;
    let limit = RUNTIME_WORKER_POLICY_CEILINGS;
    fn pick(value: Option<f64>, default: f64, ceiling: f64) -> f64 {
        value
            .filter(|v| v.is_finite())
            .unwrap_or(default)
            .clamp(0.0, ceiling)
    }
    RuntimeWorkerPolicy {
        rpc_timeout_ms: pick(
            values.rpc_timeout_ms,
            default.rpc_timeout_ms,
            limit.rpc_timeout_ms,
        ),
        revoke_deadline_ms: pick(
            values.revoke_deadline_ms,
            default.revoke_deadline_ms,
            limit.revoke_deadline_ms,
        ),
        activity_interval_ms: pick(
            values.activity_interval_ms,
            default.activity_interval_ms,
            limit.activity_interval_ms,
        ),
        service_start_timeout_ms: pick(
            values.service_start_timeout_ms,
            default.service_start_timeout_ms,
            limit.service_start_timeout_ms,
        ),
        service_plan_timeout_ms: pick(
            values.service_plan_timeout_ms,
            default.service_plan_timeout_ms,
            limit.service_plan_timeout_ms,
        ),
        max_pending_service_requests: pick(
            values.max_pending_service_requests,
            default.max_pending_service_requests as f64,
            limit.max_pending_service_requests as f64,
        )
        .max(1.0) as usize,
    }
}

/// Produce the terminal NAP-RELAY envelope for a failed execution.
/// Queries run as subscriptions in the web kernel and have no direct execution reply.
/// NAP-RELAY, napplet/naps #2 at `9f30b35`.
///
/// ```
/// use kehto_shell::relay_execution_failure;
/// use serde_json::json;
/// let request = json!({"type": "relay.subscribe", "subId": "s1"});
/// let end = relay_execution_failure(&request, "relay service unavailable").unwrap();
/// assert_eq!(end["type"], "relay.closed");
/// ```
pub fn relay_execution_failure(message: &Value, reason: &str) -> Option<Value> {
    match message.get("type")?.as_str()? {
        "relay.subscribe" => Some(json!({
            "type": "relay.closed",
            "subId": message.get("subId")?.as_str()?,
            "reason": reason,
        })),
        operation @ ("relay.publish" | "relay.publishEncrypted") => Some(json!({
            "type": format!("{operation}.result"),
            "id": message["id"].as_str().unwrap_or_default(),
            "ok": false,
            "error": reason,
        })),
        _ => None,
    }
}
