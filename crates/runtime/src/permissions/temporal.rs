use super::{ApprovalFailure, ApprovalOutcome, RuntimePermissions};
use kehto_rate_limit::{RateLimitAction, RateLimitError, RateLimitReason, RateLimiter};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub use kehto_rate_limit::{
    RateLimitDecision as TemporalDecision, RateLimitMode,
    RateLimitObservation as TemporalObservation,
};

/// An optional budget. Returning an allowed decision only clears this gate.
pub trait TemporalPolicy: Send {
    /// Charge the operation using host-attested identity, focus and time.
    fn evaluate(
        &mut self,
        observation: &TemporalObservation,
        mode: RateLimitMode,
    ) -> Result<TemporalDecision, RateLimitError>;

    /// Release a retired endpoint's startup counters.
    fn retire(&mut self, subject: &str, lifecycle: &str);
}

impl TemporalPolicy for RateLimiter {
    fn evaluate(
        &mut self,
        observation: &TemporalObservation,
        mode: RateLimitMode,
    ) -> Result<TemporalDecision, RateLimitError> {
        self.check(observation, mode)
    }

    fn retire(&mut self, subject: &str, lifecycle: &str) {
        self.retire(subject, lifecycle);
    }
}

/// Rate diagnostics omit request payloads, resource URLs and permission records.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionRateEvent {
    /// Source window.
    pub window_id: String,
    /// Operation class, or `permission.prompt` for the separate prompt budget.
    pub operation: String,
    /// Action chosen by the budget.
    pub action: RateLimitAction,
    /// Which budget was exceeded.
    pub reason: RateLimitReason,
}

impl RuntimePermissions {
    /// Charge an operation that needs only the independent temporal gate.
    ///
    /// [`Self::authorize`] and [`Self::run`] already charge once. A successful
    /// charge alone grants no interface, resource or network authority.
    pub fn charge(
        &mut self,
        window_id: &str,
        operation: &str,
        mode: RateLimitMode,
    ) -> ApprovalOutcome<()> {
        self.check_budget(window_id, operation, mode, false)
    }

    pub(super) fn charge_prompt(&mut self, window_id: &str) -> ApprovalOutcome<()> {
        self.check_budget(window_id, "permission.prompt", RateLimitMode::Enforce, true)
    }

    fn check_budget(
        &mut self,
        window_id: &str,
        operation: &str,
        mode: RateLimitMode,
        prompt: bool,
    ) -> ApprovalOutcome<()> {
        let source = self.source(window_id)?;
        if self.adapter.prompt_rate_limiter.is_none() && self.adapter.rate_limiter.is_none() {
            return Ok(());
        }
        let subject = source.subject.clone();
        let lifecycle = source.session_id.clone();
        let started = source.started;
        let fallback_focus = source.focused;
        let policy = if prompt {
            &mut self.adapter.prompt_rate_limiter
        } else {
            &mut self.adapter.rate_limiter
        };
        let Some(policy) = policy else {
            return Ok(());
        };
        let focused = match &self.focus {
            Some(provider) => catch_unwind(AssertUnwindSafe(|| provider(window_id).focused))
                .map_err(|_| ApprovalFailure::Unavailable)?,
            None => fallback_focus,
        };
        let now = (self.adapter.now)();
        let observation = TemporalObservation {
            subject,
            operation: operation.into(),
            lifecycle,
            elapsed_since_start_ms: now.saturating_sub(started) as f64,
            focused,
            now: now as f64,
        };
        let result = catch_unwind(AssertUnwindSafe(|| policy.evaluate(&observation, mode)))
            .ok()
            .and_then(Result::ok)
            .ok_or(ApprovalFailure::Unavailable)?;
        if result.reason != RateLimitReason::WithinBudget
            && let Some(report) = &mut self.adapter.on_rate_limit
        {
            super::observe(|| {
                report(PermissionRateEvent {
                    window_id: window_id.into(),
                    operation: operation.into(),
                    action: result.action,
                    reason: result.reason,
                })
            });
        }
        if !result.allowed {
            return Err(ApprovalFailure::Busy);
        }
        Ok(())
    }
}
