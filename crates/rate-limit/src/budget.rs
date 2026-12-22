use serde::{Deserialize, Serialize};
use std::fmt;

// The web contract uses Number.isSafeInteger for startup limits.
pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// What the host should do when an operation exceeds a budget.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RateLimitAction {
    /// Let the operation continue and emit an audit event.
    Flag,
    /// Stop the operation.
    Block,
    /// Let the operation continue silently.
    Ignore,
}

impl RateLimitAction {
    /// Return the web diagnostic spelling of this action.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Block => "block",
            Self::Ignore => "ignore",
        }
    }
}

impl fmt::Display for RateLimitAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Which budget determined the outcome of an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RateLimitReason {
    /// The operation fit the configured budgets.
    WithinBudget,
    /// The operation's token bucket had less than one token.
    RateExceeded,
    /// This lifecycle exhausted its startup allowance.
    BurstExceeded,
}

impl RateLimitReason {
    /// Return the web diagnostic spelling of this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WithinBudget => "within-budget",
            Self::RateExceeded => "rate-exceeded",
            Self::BurstExceeded => "burst-exceeded",
        }
    }
}

impl fmt::Display for RateLimitReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether to apply a blocking action or only report it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RateLimitMode {
    /// Apply both budgets as configured.
    #[default]
    Enforce,
    /// Replace a block with a flag while still charging the operation.
    Observe,
}

/// Startup budget shared by every operation in one endpoint lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateBurstConfig {
    /// Startup window in milliseconds. Use zero to disable the guard.
    pub window_ms: f64,
    /// Number of operations that fit in this window.
    pub max_operations: u64,
    /// Action taken on each excess operation.
    pub action: RateLimitAction,
}

/// Host-selected temporal policy. Changes preserve previously spent tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitConfig {
    /// Maximum token count per subject and operation. Zero always exceeds the budget.
    pub capacity: f64,
    /// Time in milliseconds to refill an empty token bucket.
    pub window_ms: f64,
    /// Action taken when the token bucket has less than one token.
    pub action: RateLimitAction,
    /// Positive capacity and refill multiplier for background windows.
    pub unfocused_multiplier: f64,
    /// Additional startup allowance across operations.
    pub burst: RateBurstConfig,
}

/// Trusted inputs from the host for one operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitObservation {
    /// Stable host-verified identity that owns the budget.
    pub subject: String,
    /// Operation class, for example `link.open`.
    pub operation: String,
    /// Endpoint generation shared by operations in one window.
    pub lifecycle: String,
    /// Time in milliseconds since this lifecycle began.
    pub elapsed_since_start_ms: f64,
    /// Current host-observed focus.
    pub focused: bool,
    /// Timestamp in milliseconds on the host's clock.
    pub now: f64,
}

/// Invalid host configuration or observation. The evaluator leaves counters unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateLimitError {
    /// A time window, multiplier or operation count is invalid.
    InvalidConfig,
    /// An identity is empty, the clock is invalid or elapsed time is negative.
    InvalidObservation,
    /// The legacy background multiplier must be finite and positive.
    InvalidUnfocusedMultiplier,
    /// The legacy startup window must be finite and nonnegative.
    InvalidBurstWindow,
    /// The legacy startup count is outside the safe integer range.
    InvalidBurstLimit,
}

impl fmt::Display for RateLimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "Rate limits require finite budgets in range and valid actions",
            Self::InvalidObservation => {
                "Rate observations require a subject, operation, lifecycle and finite clock"
            }
            Self::InvalidUnfocusedMultiplier => {
                "unfocusedMultiplier must be a finite number above zero"
            }
            Self::InvalidBurstWindow => {
                "burstGuard.windowMs must be a finite number of zero or more"
            }
            Self::InvalidBurstLimit => "burstGuard.maxOps must be a non-negative safe integer",
        })
    }
}

impl std::error::Error for RateLimitError {}

/// Suggest 60 operations per minute, with 20 allowed during the first three seconds.
pub const fn default_rate_limit_config() -> RateLimitConfig {
    RateLimitConfig {
        capacity: 60.0,
        window_ms: 60_000.0,
        action: RateLimitAction::Flag,
        unfocused_multiplier: 0.25,
        burst: RateBurstConfig {
            window_ms: 3_000.0,
            max_operations: 20,
            action: RateLimitAction::Block,
        },
    }
}

/// Suggest 12 approval prompts per minute, with eight allowed during startup.
pub const fn default_prompt_rate_limit_config() -> RateLimitConfig {
    RateLimitConfig {
        capacity: 12.0,
        window_ms: 60_000.0,
        action: RateLimitAction::Block,
        unfocused_multiplier: 1.0,
        burst: RateBurstConfig {
            window_ms: 3_000.0,
            max_operations: 8,
            action: RateLimitAction::Block,
        },
    }
}

/// Validate a host-selected budget before installing it.
///
/// # Errors
///
/// Returns [`RateLimitError::InvalidConfig`] for an invalid budget, including
/// a startup count outside JavaScript's safe integer range.
pub fn assert_rate_limit_config(config: &RateLimitConfig) -> Result<(), RateLimitError> {
    if !config.capacity.is_finite()
        || config.capacity < 0.0
        || !config.window_ms.is_finite()
        || config.window_ms <= 0.0
        || !config.unfocused_multiplier.is_finite()
        || config.unfocused_multiplier <= 0.0
        || !config.burst.window_ms.is_finite()
        || config.burst.window_ms < 0.0
        || config.burst.max_operations > MAX_SAFE_INTEGER
    {
        return Err(RateLimitError::InvalidConfig);
    }
    Ok(())
}

pub(crate) fn validate_observation(o: &RateLimitObservation) -> Result<(), RateLimitError> {
    if o.subject.is_empty()
        || o.operation.is_empty()
        || o.lifecycle.is_empty()
        || !o.now.is_finite()
        || !o.elapsed_since_start_ms.is_finite()
        || o.elapsed_since_start_ms < 0.0
    {
        return Err(RateLimitError::InvalidObservation);
    }
    Ok(())
}
