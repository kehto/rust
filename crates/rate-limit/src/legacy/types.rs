use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

pub use crate::RateLimitAction as Action;

/// Host-authenticated inputs accepted by the legacy evaluator.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    /// Application key, historically the applet's d-tag.
    pub napplet: String,
    /// Host-defined operation class.
    pub op_class: String,
    /// Nostr event kind, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<u32>,
    /// Payload size in bytes, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<usize>,
    /// Milliseconds since startup. Omit to skip startup counting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub init_elapsed_ms: Option<f64>,
    /// Host-owned lifecycle key. Defaults to the application key when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub init_key: Option<String>,
    /// Focus state observed by the host.
    pub focused: bool,
    /// Time elapsed in milliseconds since the last focus gain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms_since_focus_gain: Option<f64>,
    /// Timestamp in milliseconds on the host's clock.
    pub now: f64,
}

/// Disposition of a legacy operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// Continue to the other host checks.
    Pass,
    /// Stop this request.
    Reject,
    /// Stop this request and ask the user about future requests.
    Prompt,
}

/// Legacy policy for a particular application.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NappletPolicy {
    /// Skip content matchers while still enforcing temporal limits.
    Allow,
    /// Reject immediately without charging any budget.
    Deny,
    /// Ask for consent before charging any budget.
    Ask,
}

/// Token budget for a single application and operation class.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimit {
    /// Maximum token count.
    pub capacity: f64,
    /// Time in milliseconds to refill an empty bucket.
    pub window_ms: f64,
    /// Action to apply when the balance is below one token.
    pub action: Action,
}

/// Legacy startup guard applied to all operation classes in a lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurstGuard {
    /// Startup window in milliseconds. Use zero to disable the guard.
    pub window_ms: f64,
    /// Number of operations that fit in the startup window. Legacy JSON stores a
    /// number. Setters and evaluation require a nonnegative safe integer.
    pub max_ops: f64,
    /// Action to apply when the startup allowance runs out.
    pub action: Action,
}

// A missing predicate is allowed. A stored null must invalidate the config,
// otherwise a malformed policy could become an unconditional content match.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// An ordered content rule. All specified predicates must match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMatcher {
    /// Identifier included in the decision's rule ID.
    pub id: String,
    /// Operation class to match.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub op_class: Option<String>,
    /// Event kinds accepted by this rule.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub kinds: Option<Vec<f64>>,
    /// Minimum payload size in bytes, inclusive.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub min_size: Option<f64>,
    /// Required focus state.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub focused: Option<bool>,
    /// Maximum elapsed time since focus gain in milliseconds, inclusive.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_ms_since_focus_gain: Option<f64>,
    /// Action to apply when the rule matches.
    pub action: Action,
}

impl ContentMatcher {
    /// Build a rule without predicates. Set the desired predicates before adding it.
    pub fn new(id: impl Into<String>, action: Action) -> Self {
        Self {
            id: id.into(),
            op_class: None,
            kinds: None,
            min_size: None,
            focused: None,
            max_ms_since_focus_gain: None,
            action,
        }
    }
}

/// Rules and operation budgets for one application.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletRules {
    /// Limits keyed by operation class.
    pub rate_limits: BTreeMap<String, RateLimit>,
    /// Optional policy checked before the other rules.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub policy: Option<NappletPolicy>,
    /// Fallback for operation classes absent from `rate_limits`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub global_rate: Option<RateLimit>,
}

/// Persistable legacy configuration. Counters live separately in [`FirewallState`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallConfig {
    /// Per-application policy and rate limits.
    pub napplets: BTreeMap<String, NappletRules>,
    /// Content rules, evaluated in order until the first match.
    pub matchers: Vec<ContentMatcher>,
    /// Startup allowance across operation classes.
    pub burst_guard: BurstGuard,
    /// Rate limit used when an application has no more specific budget.
    pub default_rate: RateLimit,
    /// Positive capacity and refill multiplier for background windows.
    pub unfocused_multiplier: f64,
}

/// Legacy token count for one application and operation class.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    /// Tokens remaining.
    pub tokens: f64,
    /// Last refill timestamp in milliseconds.
    pub last_refill: f64,
}

/// Startup count for one legacy lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BurstCounter {
    /// Operations seen in this startup window.
    pub count: u64,
    /// Start timestamp in milliseconds.
    pub window_start: f64,
}

/// Ephemeral counters for the legacy evaluator.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FirewallState {
    /// Rate buckets keyed by [`super::to_key`].
    pub buckets: BTreeMap<String, Bucket>,
    /// Startup counters keyed by lifecycle or application.
    pub bursts: BTreeMap<String, BurstCounter>,
}

/// Legacy verdict and counters to use for the next operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateResult {
    /// Disposition for the caller.
    pub decision: Decision,
    /// Action associated with the matching rule.
    pub action: Action,
    /// Stable identifier of the matching rule.
    pub rule_id: String,
    /// Human-readable diagnostic.
    pub reason: String,
    /// Counters after considering this operation.
    pub new_state: FirewallState,
}
