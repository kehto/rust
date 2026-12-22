//! Approval outcomes, cancellation signals and bounded JSON snapshots.

use super::{ApprovalListener, CancellationSource};
use kehto_firewall::{PermissionLifetime, PermissionRequest, PermissionRequirement};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::sync::Arc;

/// Why an operation did not execute. Each domain chooses its own wire response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalFailure {
    /// A rule, explicit denial or invalid scope prevented approval.
    Denied,
    /// The caller withdrew the request, its deadline passed or the source changed.
    Cancelled,
    /// A required host service, UI or storage operation failed.
    Unavailable,
    /// The queue or an independent temporal budget rejected more work.
    Busy,
    /// No room for this grant, even after evicting eligible session decisions.
    Capacity,
}

impl ApprovalFailure {
    /// Web runtime spelling, independent of domain-specific error envelopes.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
            Self::Unavailable => "unavailable",
            Self::Busy => "busy",
            Self::Capacity => "capacity",
        }
    }
}

impl fmt::Display for ApprovalFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for ApprovalFailure {}

/// An executed operation's value or the reason execution did not complete.
pub type ApprovalOutcome<T> = Result<T, ApprovalFailure>;

/// The host can answer only for the scopes presented in an [`ApprovalPrompt`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", content = "lifetime", rename_all = "lowercase")]
pub enum ApprovalAnswer {
    /// Approve each displayed requirement for the chosen lifetime.
    Allow(PermissionLifetime),
    /// Reject the operation. A once-only denial leaves no record.
    Deny(PermissionLifetime),
    /// Dismiss the prompt without making a policy decision.
    Cancel,
}

/// Cooperative cancellation for an operation and all of its deferred effects.
///
/// Clones share a per-request flag and a window generation. Retain the signal
/// until the last reply and check it again before each asynchronous side effect.
#[derive(Clone, Debug, Default)]
pub struct ApprovalSignal {
    request: Arc<CancellationSource>,
    generation: Arc<CancellationSource>,
    endpoint: Option<Arc<CancellationSource>>,
}

impl ApprovalSignal {
    pub(crate) fn issued(generation: Arc<CancellationSource>) -> Self {
        Self {
            generation,
            ..Self::default()
        }
    }

    /// A scoped service operation also ends when its service detaches.
    pub(crate) fn bound_to(mut self, lease: Arc<CancellationSource>) -> Self {
        self.endpoint = Some(lease);
        self
    }

    /// Whether the request, its permission generation or its service has been cancelled.
    pub fn aborted(&self) -> bool {
        self.request.cancelled()
            || self.generation.cancelled()
            || self
                .endpoint
                .as_ref()
                .is_some_and(|lease| lease.cancelled())
    }

    /// Subscribe to cancellation of this operation, its window, or its service.
    ///
    /// The listener receives exactly one notification. If cancellation has
    /// already happened, the notification is ready immediately. Dropping the
    /// listener removes it without affecting other listeners or the operation.
    ///
    /// ```
    /// use kehto_runtime::ApprovalCancellation;
    /// use std::sync::mpsc::TryRecvError;
    ///
    /// let operation = ApprovalCancellation::default();
    /// let listener = operation.signal.listen();
    /// assert_eq!(listener.try_wait(), Err(TryRecvError::Empty));
    /// operation.abort();
    /// listener.wait().unwrap();
    /// ```
    pub fn listen(&self) -> ApprovalListener {
        ApprovalListener::new(
            [&self.request, &self.generation]
                .into_iter()
                .chain(self.endpoint.iter()),
        )
    }

    /// Return [`ApprovalFailure::Cancelled`] when the operation must stop.
    /// Use this before each deferred side effect and before publishing a result.
    pub fn check(&self) -> ApprovalOutcome<()> {
        if self.aborted() {
            Err(ApprovalFailure::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Abort this request only. An unrelated operation in the same window stays live.
    pub fn cancel(&self) {
        self.request.cancel();
    }

    pub(super) fn same_request(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.request, &other.request)
    }
}

/// A host-owned abort handle for a cloned [`ApprovalSignal`].
#[derive(Clone, Debug, Default)]
pub struct ApprovalCancellation {
    /// The signal seen by the prompt and the operation.
    pub signal: ApprovalSignal,
}

impl ApprovalCancellation {
    /// Withdraw this request. Repeated calls have no further effect.
    pub fn abort(&self) {
        self.signal.cancel();
    }
}

/// An immutable-at-issuance snapshot. The coordinator keeps its own copy of the scopes.
#[derive(Clone, Debug)]
pub struct ApprovalPrompt {
    /// Authenticated principal, host-owned request ID and all normalized requirements.
    pub request: PermissionRequest,
    /// Only the missing scopes that standing rules do not already cover.
    pub missing: Vec<PermissionRequirement>,
    /// Cancellation for the prompt and any operation it approves.
    pub signal: ApprovalSignal,
    /// Valid positive answers. A denial may always be once-only.
    pub allow_lifetimes: Vec<PermissionLifetime>,
}

/// Copy a message only if it fits the web coordinator's JSON limits.
///
/// The budget counts up to 8,192 values at depth 32 or less, and 1,048,576
/// UTF-16 code units across strings and property names, including array indices.
/// Owned JSON has no accessors, object prototypes or cycles.
pub fn snapshot_approval_envelope(message: &Value) -> Option<Value> {
    fn visit(value: &Value, depth: usize, nodes: &mut usize, text: &mut usize) -> Option<()> {
        *nodes = nodes.checked_sub(1)?;
        if depth > 32 {
            return None;
        }
        match value {
            Value::Object(object) => {
                for (key, child) in object {
                    *text = text.checked_sub(key.encode_utf16().count())?;
                    visit(child, depth + 1, nodes, text)?;
                }
            }
            Value::Array(values) => {
                for (index, child) in values.iter().enumerate() {
                    let digits = index.checked_ilog10().unwrap_or_default() as usize + 1;
                    *text = text.checked_sub(digits)?;
                    visit(child, depth + 1, nodes, text)?;
                }
            }
            Value::String(s) => *text = text.checked_sub(s.encode_utf16().count())?,
            _ => {}
        }
        Some(())
    }
    visit(message, 0, &mut 8192, &mut 1_048_576)?;
    Some(message.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribing_and_dropping_release_all_three_cancellation_sources() {
        let signal = ApprovalSignal::default().bound_to(Arc::default());
        let sources = [
            &signal.request,
            &signal.generation,
            signal.endpoint.as_ref().unwrap(),
        ];
        let missing = || sources.iter().all(|source| !source.has_listeners());
        assert!(missing());
        let removed = signal.listen();
        assert!(sources.iter().all(|source| source.has_listeners()));
        drop(removed);
        assert!(missing());
        let retained = signal.listen();
        drop(signal.listen());
        signal.cancel();
        assert_eq!(retained.try_wait(), Ok(()));
        assert!(missing());
    }

    #[test]
    fn retiring_a_service_ends_only_its_bound_operation() {
        let policy = Arc::new(CancellationSource::default());
        let lease = Arc::new(CancellationSource::default());
        let original = ApprovalSignal::issued(policy.clone());
        let bound = original.clone().bound_to(lease.clone());
        let copy = bound.clone();
        assert!(bound.check().is_ok());
        lease.cancel();
        assert!(copy.aborted() && bound.aborted());
        assert!(!original.aborted());
        let replacement = original.clone().bound_to(Arc::default());
        assert!(!replacement.aborted());
        policy.cancel();
        assert!(original.aborted() && replacement.aborted());
    }

    #[test]
    fn an_individual_abort_propagates_through_a_lease_without_revoking_a_sibling() {
        let policy = Arc::new(CancellationSource::default());
        let lease = Arc::new(CancellationSource::default());
        let original = ApprovalSignal::issued(policy.clone());
        let first = original.clone().bound_to(lease.clone());
        let sibling = ApprovalSignal::issued(policy).bound_to(lease);
        first.cancel();
        assert!(first.aborted() && original.aborted());
        assert!(!sibling.aborted());
    }
}
