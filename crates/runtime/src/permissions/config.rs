use super::{
    ApprovalAnswer, ApprovalPrompt, PermissionPersistence, PermissionRateEvent,
    PermissionStorageFailure, TemporalPolicy,
};
use kehto_firewall::{
    PermissionError, PermissionPolicyOptions, PermissionRequest, PermissionRequirement,
    PermissionRuleAction,
};
use std::fmt;
use std::time::Instant;

/// Invalid approval queue or policy limits. Construction fails before admitting a source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermissionConfigError {
    /// A zero queue size or an invalid timer duration.
    QueueLimits,
    /// The pure firewall rejected a host-selected bound.
    Policy(PermissionError),
}

impl fmt::Display for PermissionConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueLimits => f.write_str("Invalid approval queue limits"),
            Self::Policy(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PermissionConfigError {}

/// Synchronous UI hook. Asynchronous hosts can instead drive the approval queue.
pub type PromptHandler = Box<dyn FnMut(&ApprovalPrompt) -> ApprovalAnswer + Send>;

/// Resolve missing requirements with the host's current rules, without storing a grant.
pub type DefaultDecision =
    Box<dyn Fn(&PermissionRequest, &[PermissionRequirement]) -> PermissionRuleAction + Send>;

/// Optional additional ACL check, including at the point of admission revalidation.
pub type PermissionGate =
    Box<dyn Fn(&str, &[PermissionRequirement], PermissionPhase) -> bool + Send>;

/// Startup checks precede namespace installation. Operation checks follow installation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermissionPhase {
    /// The host is deciding which interfaces a new document can see.
    Admission,
    /// A registered source is requesting an operation.
    Operation,
}

/// Host choices for [`super::RuntimePermissions`]. No implicit prompt, rate limiter or storage.
///
/// The clock must return monotonic milliseconds. The default uses [`Instant`].
/// Inject a platform clock on targets without a native monotonic clock.
pub struct PermissionAdapter {
    /// UI callback for synchronous authorization. Absence fails closed on uncovered scopes.
    pub prompt: Option<PromptHandler>,
    /// Live default rules evaluated after stored decisions and before the prompt budget.
    pub default_decision: Option<DefaultDecision>,
    /// Further restrictions. The runtime still checks session, domain and ACL independently.
    pub allowed: Option<PermissionGate>,
    /// Exact category registry and limits enforced by `kehto-firewall`.
    pub policy: PermissionPolicyOptions,
    /// Maximum queued or prompting requests. Default 64.
    pub max_pending: usize,
    /// Approval timeout, including time queued. Execution has a separate domain deadline.
    pub timeout_ms: u64,
    /// Host monotonic clock in milliseconds.
    pub now: Box<dyn Fn() -> u64 + Send>,
    /// Durable grant backend. Omission disables persistent approvals.
    pub persistence: Option<Box<dyn PermissionPersistence>>,
    /// Receives the category of a failure, never stored records.
    pub on_storage_error: Option<Box<dyn FnMut(PermissionStorageFailure) + Send>>,
    /// Optional budget for operations, independent of grants.
    pub rate_limiter: Option<Box<dyn TemporalPolicy>>,
    /// Budget charged only when presenting a new prompt.
    pub prompt_rate_limiter: Option<Box<dyn TemporalPolicy>>,
    /// Diagnostic callback for operations outside their temporal budget.
    pub on_rate_limit: Option<Box<dyn FnMut(PermissionRateEvent) + Send>>,
}

impl Default for PermissionAdapter {
    fn default() -> Self {
        let start = std::sync::OnceLock::new();
        Self {
            prompt: None,
            default_decision: None,
            allowed: None,
            policy: PermissionPolicyOptions::default(),
            max_pending: 64,
            timeout_ms: 60_000,
            now: Box::new(move || start.get_or_init(Instant::now).elapsed().as_millis() as u64),
            persistence: None,
            on_storage_error: None,
            rate_limiter: None,
            prompt_rate_limiter: None,
            on_rate_limit: None,
        }
    }
}
