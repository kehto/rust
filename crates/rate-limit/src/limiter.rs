use crate::{
    RateLimitAction, RateLimitConfig, RateLimitError, RateLimitMode, RateLimitObservation,
    RateLimitReason, assert_rate_limit_config, budget::validate_observation,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Tokens remaining for a subject and operation.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateBucket {
    /// Fractional balance after charging an operation.
    pub tokens: f64,
    /// Last refill timestamp in milliseconds. This never moves backwards.
    pub updated_at: f64,
}

/// Operations observed during the current startup window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateBurst {
    /// Operations seen, including those that exceeded the startup budget.
    pub count: u64,
    /// Timestamp of the first observation in this window, in milliseconds.
    pub started_at: f64,
}

/// Ephemeral counters keyed by JSON pairs, as in the web implementation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimitState {
    /// Tokens keyed by `[subject, operation]`, shared across lifecycles.
    pub buckets: BTreeMap<String, RateBucket>,
    /// Startup counts keyed by `[subject, lifecycle]`, shared across operations.
    pub bursts: BTreeMap<String, RateBurst>,
}

/// Result for callers that keep counters in a [`RateLimiter`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RateLimitDecision {
    /// Whether this operation cleared the temporal gate.
    pub allowed: bool,
    /// What to do with this operation.
    pub action: RateLimitAction,
    /// The budget that determined the result.
    pub reason: RateLimitReason,
}

/// Decision and advanced counters. The caller can feed the state into the next evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateLimitResult {
    /// Whether this operation cleared the temporal gate.
    pub allowed: bool,
    /// What to do with this operation.
    pub action: RateLimitAction,
    /// The budget that determined the result.
    pub reason: RateLimitReason,
    /// Immutable snapshot after this observation.
    pub state: RateLimitState,
}

impl RateLimitDecision {
    fn new(reason: RateLimitReason, action: RateLimitAction) -> Self {
        Self {
            allowed: action != RateLimitAction::Block,
            action,
            reason,
        }
    }

    fn with_state(self, state: RateLimitState) -> RateLimitResult {
        RateLimitResult {
            allowed: self.allowed,
            action: self.action,
            reason: self.reason,
            state,
        }
    }
}

/// Create empty counters for [`evaluate_rate_limit`].
pub fn create_rate_limit_state() -> RateLimitState {
    RateLimitState::default()
}

fn key(subject: &str, name: &str) -> String {
    // Strings always have a JSON encoding. Joining with ':' would merge unrelated subjects.
    serde_json::to_string(&[subject, name]).expect("string pair encodes as JSON")
}

// Only these two counters can change. Keeping the calculation independent of map
// layout lets the legacy adapter reuse the same math with its own key format.
pub(crate) struct Charge {
    pub decision: RateLimitDecision,
    pub bucket: Option<RateBucket>,
    pub burst: Option<RateBurst>,
}

pub(crate) fn charge(
    config: &RateLimitConfig,
    o: &RateLimitObservation,
    previous_bucket: Option<RateBucket>,
    previous_burst: Option<RateBurst>,
) -> Result<Charge, RateLimitError> {
    assert_rate_limit_config(config)?;
    validate_observation(o)?;

    let burst = if o.elapsed_since_start_ms < config.burst.window_ms {
        let mut next = previous_burst
            .filter(|b| o.now - b.started_at < config.burst.window_ms)
            .unwrap_or(RateBurst {
                count: 0,
                started_at: o.now,
            });
        next.count = next.count.saturating_add(1);
        if next.count > config.burst.max_operations {
            return Ok(Charge {
                decision: RateLimitDecision::new(
                    RateLimitReason::BurstExceeded,
                    config.burst.action,
                ),
                bucket: None,
                burst: Some(next),
            });
        }
        Some(next)
    } else {
        None
    };

    let capacity = config.capacity
        * if o.focused {
            1.0
        } else {
            config.unfocused_multiplier
        };
    let previous = previous_bucket.unwrap_or(RateBucket {
        tokens: capacity,
        updated_at: o.now,
    });
    let updated_at = previous.updated_at.max(o.now);
    let elapsed = updated_at - previous.updated_at;
    let mut tokens = capacity.min(previous.tokens + elapsed * (capacity / config.window_ms));
    let decision = if tokens < 1.0 {
        RateLimitDecision::new(RateLimitReason::RateExceeded, config.action)
    } else {
        tokens -= 1.0;
        RateLimitDecision::new(RateLimitReason::WithinBudget, RateLimitAction::Ignore)
    };
    Ok(Charge {
        decision,
        bucket: Some(RateBucket { tokens, updated_at }),
        burst,
    })
}

impl RateLimitState {
    fn advance(
        &mut self,
        config: &RateLimitConfig,
        observation: &RateLimitObservation,
    ) -> Result<RateLimitDecision, RateLimitError> {
        let bucket_key = key(&observation.subject, &observation.operation);
        let burst_key = key(&observation.subject, &observation.lifecycle);
        let next = charge(
            config,
            observation,
            self.buckets.get(&bucket_key).copied(),
            self.bursts.get(&burst_key).copied(),
        )?;
        if let Some(burst) = next.burst {
            self.bursts.insert(burst_key, burst);
        }
        if let Some(bucket) = next.bucket {
            self.buckets.insert(bucket_key, bucket);
        }
        Ok(next.decision)
    }
}

/// Evaluate one operation without mutating the caller's counters.
///
/// # Errors
///
/// Invalid budgets or observations return a [`RateLimitError`] before charging.
///
/// ```
/// use kehto_rate_limit::*;
/// let initial = create_rate_limit_state();
/// let result = evaluate_rate_limit(&default_rate_limit_config(), &initial, &RateLimitObservation {
///     subject: "app".into(), operation: "link.open".into(), lifecycle: "frame:1".into(),
///     now: 0.0, elapsed_since_start_ms: 0.0, focused: true,
/// })?;
/// assert!(initial.buckets.is_empty());
/// assert_eq!(result.state.buckets.len(), 1);
/// # Ok::<(), RateLimitError>(())
/// ```
pub fn evaluate_rate_limit(
    config: &RateLimitConfig,
    state: &RateLimitState,
    observation: &RateLimitObservation,
) -> Result<RateLimitResult, RateLimitError> {
    let mut next = state.clone();
    let decision = next.advance(config, observation)?;
    Ok(decision.with_state(next))
}

/// Return counters with one startup budget removed. Operation tokens survive retirement.
pub fn retire_rate_limit_lifecycle(
    state: &RateLimitState,
    subject: &str,
    lifecycle: &str,
) -> RateLimitState {
    let mut next = state.clone();
    next.bursts.remove(&key(subject, lifecycle));
    next
}

/// Explicit, host-owned temporal policy with in-memory counters.
#[derive(Debug)]
pub struct RateLimiter {
    config: RateLimitConfig,
    state: RateLimitState,
}

/// Construct an independent limiter from a validated configuration.
///
/// # Errors
///
/// Invalid budgets return [`RateLimitError::InvalidConfig`].
pub fn create_rate_limiter(initial: RateLimitConfig) -> Result<RateLimiter, RateLimitError> {
    assert_rate_limit_config(&initial)?;
    Ok(RateLimiter {
        config: initial,
        state: create_rate_limit_state(),
    })
}

impl RateLimiter {
    /// Inspect the installed budget without access to the mutable counters.
    pub fn config(&self) -> &RateLimitConfig {
        &self.config
    }

    /// Keep the counters and install a new budget for subsequent operations.
    ///
    /// # Errors
    ///
    /// Invalid budgets return [`RateLimitError::InvalidConfig`] and leave the old budget intact.
    pub fn set_config(&mut self, next: RateLimitConfig) -> Result<(), RateLimitError> {
        assert_rate_limit_config(&next)?;
        self.config = next;
        Ok(())
    }

    /// Charge one operation and return the decision without copying counter maps.
    ///
    /// # Errors
    ///
    /// Invalid observations return [`RateLimitError::InvalidObservation`].
    pub fn check(
        &mut self,
        observation: &RateLimitObservation,
        mode: RateLimitMode,
    ) -> Result<RateLimitDecision, RateLimitError> {
        let decision = self.state.advance(&self.config, observation)?;
        if mode == RateLimitMode::Observe && decision.action == RateLimitAction::Block {
            return Ok(RateLimitDecision::new(
                decision.reason,
                RateLimitAction::Flag,
            ));
        }
        Ok(decision)
    }

    /// Charge one operation and return the decision plus a counter snapshot.
    ///
    /// # Errors
    ///
    /// Invalid observations return [`RateLimitError::InvalidObservation`] and leave counters intact.
    pub fn evaluate(
        &mut self,
        observation: &RateLimitObservation,
        mode: RateLimitMode,
    ) -> Result<RateLimitResult, RateLimitError> {
        let decision = self.check(observation, mode)?;
        Ok(decision.with_state(self.state.clone()))
    }

    /// Retire the startup count for one endpoint. Repeated calls are harmless.
    pub fn retire(&mut self, subject: &str, lifecycle: &str) {
        self.state.bursts.remove(&key(subject, lifecycle));
    }
}
