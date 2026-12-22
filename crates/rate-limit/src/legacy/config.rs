use super::{
    Action, BurstGuard, ContentMatcher, FirewallConfig, FirewallState, NappletPolicy, RateLimit,
};
use crate::{RateLimitError, budget::MAX_SAFE_INTEGER, default_rate_limit_config};

/// Default action for a sustained excess.
pub const DEFAULT_EXCEED_ACTION: Action = default_rate_limit_config().action;
/// Default action for excess startup traffic.
pub const DEFAULT_BURST_ACTION: Action = default_rate_limit_config().burst.action;
/// Background capacity multiplier in the suggested operation budget.
pub const DEFAULT_UNFOCUSED_MULTIPLIER: f64 = default_rate_limit_config().unfocused_multiplier;
/// Tokens available in a full operation bucket.
pub const DEFAULT_RATE_CAPACITY: f64 = default_rate_limit_config().capacity;
/// Milliseconds to refill an empty operation bucket.
pub const DEFAULT_RATE_WINDOW_MS: f64 = default_rate_limit_config().window_ms;
/// Milliseconds during which the startup guard applies.
pub const DEFAULT_BURST_WINDOW_MS: f64 = default_rate_limit_config().burst.window_ms;
/// Operations allowed during startup.
pub const DEFAULT_BURST_MAX_OPS: f64 = default_rate_limit_config().burst.max_operations as f64;

/// Build the historical operation and startup budgets with no per-app rules.
pub fn default_config() -> FirewallConfig {
    FirewallConfig {
        napplets: Default::default(),
        matchers: Vec::new(),
        burst_guard: BurstGuard {
            window_ms: DEFAULT_BURST_WINDOW_MS,
            max_ops: DEFAULT_BURST_MAX_OPS,
            action: DEFAULT_BURST_ACTION,
        },
        default_rate: RateLimit {
            capacity: DEFAULT_RATE_CAPACITY,
            window_ms: DEFAULT_RATE_WINDOW_MS,
            action: DEFAULT_EXCEED_ACTION,
        },
        unfocused_multiplier: DEFAULT_UNFOCUSED_MULTIPLIER,
    }
}

/// Start with no rate or startup counters.
pub fn create_state() -> FirewallState {
    FirewallState::default()
}

/// Return a copy with the supplied per-application policy.
#[must_use]
pub fn set_policy(config: &FirewallConfig, napplet: &str, policy: NappletPolicy) -> FirewallConfig {
    let mut next = config.clone();
    next.napplets.entry(napplet.into()).or_default().policy = Some(policy);
    next
}

/// Return a copy with a limit for one application and operation class.
#[must_use]
pub fn set_rate_limit(
    config: &FirewallConfig,
    napplet: &str,
    op_class: &str,
    limit: RateLimit,
) -> FirewallConfig {
    let mut next = config.clone();
    next.napplets
        .entry(napplet.into())
        .or_default()
        .rate_limits
        .insert(op_class.into(), limit);
    next
}

/// Return a copy with a fallback limit for one application's unlisted operations.
#[must_use]
pub fn set_global_rate(config: &FirewallConfig, napplet: &str, limit: RateLimit) -> FirewallConfig {
    let mut next = config.clone();
    next.napplets.entry(napplet.into()).or_default().global_rate = Some(limit);
    next
}

/// Scale background capacity and refill speed without changing the original policy.
///
/// # Errors
///
/// The multiplier must be finite and positive.
pub fn set_unfocused_multiplier(
    config: &FirewallConfig,
    multiplier: f64,
) -> Result<FirewallConfig, RateLimitError> {
    if !multiplier.is_finite() || multiplier <= 0.0 {
        return Err(RateLimitError::InvalidUnfocusedMultiplier);
    }
    Ok(FirewallConfig {
        unfocused_multiplier: multiplier,
        ..config.clone()
    })
}

impl BurstGuard {
    // The web loader accepts numbers before range validation. Dropping the
    // whole config here would silently erase unrelated saved policies.
    pub(super) fn checked_max_ops(self) -> Option<u64> {
        (self.max_ops.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER as f64).contains(&self.max_ops))
            .then_some(self.max_ops as u64)
    }
}

/// Return a copy with a new startup guard. A zero window disables the guard.
///
/// # Errors
///
/// The window must be finite and nonnegative. The count must be a safe integer.
pub fn set_burst_guard(
    config: &FirewallConfig,
    guard: BurstGuard,
) -> Result<FirewallConfig, RateLimitError> {
    if !guard.window_ms.is_finite() || guard.window_ms < 0.0 {
        return Err(RateLimitError::InvalidBurstWindow);
    }
    if guard.checked_max_ops().is_none() {
        return Err(RateLimitError::InvalidBurstLimit);
    }
    Ok(FirewallConfig {
        burst_guard: guard,
        ..config.clone()
    })
}

/// Append a matcher after existing rules in a copy of the supplied configuration.
#[must_use]
pub fn add_matcher(config: &FirewallConfig, matcher: ContentMatcher) -> FirewallConfig {
    let mut next = config.clone();
    next.matchers.push(matcher);
    next
}

/// Encode settings for a web-compatible storage adapter. Counters stay in memory.
pub fn serialize(config: &FirewallConfig) -> String {
    serde_json::to_string(config).expect("legacy policy uses string keys")
}

/// Decode web settings. An invalid shape or malformed JSON restores the defaults.
///
/// The host still validates the selected budget when it evaluates an operation.
pub fn deserialize(json: &str) -> FirewallConfig {
    serde_json::from_str(json).unwrap_or_else(|_| default_config())
}
