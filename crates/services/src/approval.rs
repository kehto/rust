//! Map runtime authorization failures to safe domain-specific feedback.

use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ApprovalFailure, ServiceRuntimeContext};

/// The host cannot store additional permission grants.
pub const APPROVAL_CAPACITY: &str = "approval capacity reached";
/// A rate limit or queue prevented execution.
pub const APPROVAL_BUSY: &str = "approval busy";
/// No prompt or durable decision could be obtained.
pub const APPROVAL_UNAVAILABLE: &str = "approval unavailable";

/// Return the domain's denial reason only when a policy decision blocked execution.
///
/// A domain with a specific cancellation code can match `Cancelled` separately.
///
/// ```
/// use kehto_services::approval_failure;
/// use kehto_runtime::ApprovalFailure;
///
/// assert_eq!(approval_failure(ApprovalFailure::Busy, "user-denied"), "approval busy");
/// ```
pub fn approval_failure(status: ApprovalFailure, denied: &str) -> &str {
    match status {
        ApprovalFailure::Capacity => APPROVAL_CAPACITY,
        ApprovalFailure::Busy => APPROVAL_BUSY,
        ApprovalFailure::Unavailable => APPROVAL_UNAVAILABLE,
        ApprovalFailure::Denied | ApprovalFailure::Cancelled => denied,
    }
}

/// Cancellation includes revocation and maps to a denial unless the NAP says otherwise.
pub fn is_approval_denial(status: ApprovalFailure) -> bool {
    matches!(status, ApprovalFailure::Denied | ApprovalFailure::Cancelled)
}

/// Whether this runtime can authorize operations against scoped grants.
pub fn permissions_enabled(context: Option<&ServiceRuntimeContext>) -> bool {
    context
        .and_then(ServiceRuntimeContext::max_permission_requirements)
        .is_some()
}

pub(crate) fn resource(domain: &str, operation: &str, key: &str) -> PermissionRequirement {
    PermissionRequirement {
        category: PermissionCategory::Resource,
        domain: domain.into(),
        operation: operation.into(),
        scope: PermissionScope::exact(key),
    }
}

type WarningSink = Box<dyn FnMut(&str) + Send>;

/// Per-instance migration diagnostic. Keep a separate instance for each warning ID.
///
/// Static messages must contain only the ID, migration advice and rate limit.
/// Requests and credentials must never be formatted into these messages.
#[derive(Default)]
pub struct LegacyWarning {
    warned: bool,
    sink: Option<WarningSink>,
}

impl LegacyWarning {
    /// Log the first actual use of a retained path to the host's standard error.
    pub fn new() -> Self {
        Self::default()
    }

    /// Redirect the diagnostic to a host-owned sink.
    pub fn with_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.sink = Some(Box::new(sink));
        self
    }

    /// Deliver one actionable message for this service's lifetime.
    pub fn warn_once(&mut self, message: &'static str) {
        if self.warned {
            return;
        }
        self.warned = true;
        if let Some(sink) = &mut self.sink {
            sink(message);
        } else {
            eprintln!("{message}");
        }
    }
}
