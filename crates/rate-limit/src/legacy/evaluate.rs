use super::{
    Action, Bucket, BurstCounter, ContentMatcher, Decision, EvaluateResult, FirewallConfig,
    FirewallState, NappletPolicy, Observation, RateLimit,
};
use crate::{
    RateBucket, RateBurst, RateBurstConfig, RateLimitConfig, RateLimitError, RateLimitObservation,
    RateLimitReason, limiter::charge,
};

/// Return the historical `napplet:opClass` key used by legacy diagnostics.
///
/// New code should use the current limiter, whose pair keys avoid delimiter collisions.
pub fn to_key(napplet: &str, op_class: &str) -> String {
    format!("{napplet}:{op_class}")
}

fn matches(m: &ContentMatcher, o: &Observation) -> bool {
    m.op_class.as_ref().is_none_or(|class| *class == o.op_class)
        && m.kinds
            .as_ref()
            .is_none_or(|kinds| o.kind.is_some_and(|kind| kinds.contains(&f64::from(kind))))
        && m.min_size
            .is_none_or(|min| o.size.is_some_and(|size| size as f64 >= min))
        && m.focused.is_none_or(|focused| focused == o.focused)
        && m.max_ms_since_focus_gain
            .is_none_or(|max| o.ms_since_focus_gain.is_some_and(|ms| ms <= max))
}

fn budget(config: &FirewallConfig, o: &Observation) -> (RateLimit, &'static str) {
    if let Some(rules) = config.napplets.get(&o.napplet) {
        if let Some(limit) = rules.rate_limits.get(&o.op_class) {
            return (*limit, "rate:opclass");
        }
        if let Some(limit) = rules.global_rate {
            return (limit, "rate:global");
        }
    }
    (config.default_rate, "rate:default")
}

fn verdict(
    action: Action,
    rule_id: &str,
    reason: String,
    new_state: FirewallState,
) -> EvaluateResult {
    EvaluateResult {
        decision: if action == Action::Block {
            Decision::Reject
        } else {
            Decision::Pass
        },
        action,
        rule_id: rule_id.into(),
        reason,
        new_state,
    }
}

/// Apply legacy policy, startup guard, content matchers and sustained budget in order.
///
/// The first matching content rule wins. A matching rule consumes startup allowance
/// but leaves operation tokens unchanged. An explicit allow skips content matchers
/// and still charges both budgets.
///
/// # Errors
///
/// Invalid temporal inputs return [`RateLimitError`] without changing any counters.
pub fn evaluate(
    config: &FirewallConfig,
    state: &FirewallState,
    observation: &Observation,
) -> Result<EvaluateResult, RateLimitError> {
    let napplet = &observation.napplet;
    let policy = config.napplets.get(napplet).and_then(|r| r.policy);
    match policy {
        Some(NappletPolicy::Deny) => {
            return Ok(verdict(
                Action::Block,
                "policy:deny",
                format!("napplet {napplet} has deny policy — always rejected"),
                state.clone(),
            ));
        }
        Some(NappletPolicy::Ask) => {
            return Ok(EvaluateResult {
                decision: Decision::Prompt,
                action: Action::Block,
                rule_id: "policy:ask".into(),
                reason: format!("napplet {napplet} has ask policy — prompting for consent"),
                new_state: state.clone(),
            });
        }
        _ => {}
    }

    let (limit, rule_id) = budget(config, observation);
    let bucket_key = to_key(napplet, &observation.op_class);
    let burst_key = observation.init_key.as_ref().unwrap_or(napplet);
    let elapsed = observation
        .init_elapsed_ms
        .unwrap_or(config.burst_guard.window_ms);
    let charged = charge(
        &RateLimitConfig {
            capacity: limit.capacity,
            window_ms: limit.window_ms,
            action: limit.action,
            unfocused_multiplier: config.unfocused_multiplier,
            burst: RateBurstConfig {
                window_ms: config.burst_guard.window_ms,
                max_operations: config
                    .burst_guard
                    .checked_max_ops()
                    .ok_or(RateLimitError::InvalidConfig)?,
                action: config.burst_guard.action,
            },
        },
        &RateLimitObservation {
            subject: napplet.clone(),
            operation: observation.op_class.clone(),
            lifecycle: burst_key.clone(),
            elapsed_since_start_ms: if elapsed < 0.0 { 0.0 } else { elapsed },
            focused: observation.focused,
            now: observation.now,
        },
        state.buckets.get(&bucket_key).map(|b| RateBucket {
            tokens: b.tokens,
            updated_at: b.last_refill,
        }),
        state.bursts.get(burst_key).map(|b| RateBurst {
            count: b.count,
            started_at: b.window_start,
        }),
    )?;
    let mut next = state.clone();
    if let Some(burst) = charged.burst {
        next.bursts.insert(
            burst_key.clone(),
            BurstCounter {
                count: burst.count,
                window_start: burst.started_at,
            },
        );
    }
    let Some(bucket) = charged.bucket else {
        return Ok(verdict(
            charged.decision.action,
            "burst",
            "init-burst limit exceeded".into(),
            next,
        ));
    };

    if policy != Some(NappletPolicy::Allow)
        && let Some(rule) = config
            .matchers
            .iter()
            .find(|rule| matches(rule, observation))
    {
        return Ok(verdict(
            rule.action,
            &format!("matcher:{}", rule.id),
            format!("content matcher '{}' fired", rule.id),
            next,
        ));
    }
    next.buckets.insert(
        bucket_key,
        Bucket {
            tokens: bucket.tokens,
            last_refill: bucket.updated_at,
        },
    );
    let reason = if charged.decision.reason == RateLimitReason::WithinBudget {
        format!("within budget ({rule_id})")
    } else {
        "rate limit exceeded".into()
    };
    Ok(verdict(charged.decision.action, rule_id, reason, next))
}
