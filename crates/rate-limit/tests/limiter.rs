//! Boundary cases from the independent temporal budgets suite in kehto/web.
use kehto_rate_limit::{
    RateBurstConfig, RateLimitAction::*, RateLimitConfig, RateLimitError, RateLimitMode::*,
    RateLimitObservation, RateLimitReason::*, assert_rate_limit_config, create_rate_limit_state,
    create_rate_limiter, default_prompt_rate_limit_config, default_rate_limit_config,
    evaluate_rate_limit, retire_rate_limit_lifecycle,
};

fn observation() -> RateLimitObservation {
    RateLimitObservation {
        subject: "35129:publisher:app".into(),
        operation: "link.open".into(),
        lifecycle: "frame:1".into(),
        elapsed_since_start_ms: 4_000.0,
        focused: true,
        now: 4_000.0,
    }
}

fn blocking() -> RateLimitConfig {
    RateLimitConfig {
        action: Block,
        ..default_rate_limit_config()
    }
}

#[test]
fn sustained_load_refill_and_clock_skew() {
    let mut o = observation();
    let mut limiter = create_rate_limiter(blocking()).unwrap();
    for _ in 0..60 {
        assert!(limiter.check(&o, Enforce).unwrap().allowed);
    }
    for now in [4_000.0, 4_500.0, 3_000.0, 4_500.0, 4_999.0] {
        o.now = now;
        let result = limiter.check(&o, Enforce).unwrap();
        assert_eq!(result.reason, RateExceeded);
        assert!(!result.allowed);
    }
    o.now = 5_000.0;
    assert!(limiter.check(&o, Enforce).unwrap().allowed);
}

#[test]
fn startup_budget_is_shared_across_operations_but_never_between_lifecycles() {
    let mut o = observation();
    o.elapsed_since_start_ms = 0.0;
    let mut limiter = create_rate_limiter(blocking()).unwrap();
    for i in 0..20 {
        o.operation = format!("operation:{i}");
        assert_eq!(limiter.check(&o, Enforce).unwrap().reason, WithinBudget);
    }
    o.operation = "link.open".into();
    let denied = limiter.evaluate(&o, Enforce).unwrap();
    assert_eq!(denied.reason, BurstExceeded);
    assert_eq!(denied.state.buckets.len(), 20);
    assert_eq!(limiter.check(&o, Observe).unwrap().action, Flag);
    o.lifecycle = "frame:2".into();
    assert!(limiter.check(&o, Enforce).unwrap().allowed);
    o.lifecycle = "frame:1".into();
    o.now += 3_000.0;
    let reopened = limiter.evaluate(&o, Enforce).unwrap();
    assert!(reopened.allowed);
    assert_eq!(reopened.state.bursts.len(), 2);
    assert!(reopened.state.bursts.values().all(|burst| burst.count == 1));
}

#[test]
fn retiring_a_lifecycle_preserves_the_shared_token_budget_and_snapshot() {
    let c = RateLimitConfig {
        capacity: 1.0,
        ..blocking()
    };
    let mut o = observation();
    o.elapsed_since_start_ms = 0.0;
    let initial = create_rate_limit_state();
    let first = evaluate_rate_limit(&c, &initial, &o).unwrap();
    assert!(initial.buckets.is_empty() && initial.bursts.is_empty());
    let next = retire_rate_limit_lifecycle(&first.state, &o.subject, &o.lifecycle);
    assert_eq!(first.state.bursts.len(), 1);
    assert!(next.bursts.is_empty());
    assert_eq!(first.state.buckets, next.buckets);
    assert_eq!(
        next,
        retire_rate_limit_lifecycle(&next, &o.subject, &o.lifecycle)
    );
    o.lifecycle = "frame:2".into();
    assert_eq!(
        evaluate_rate_limit(&c, &next, &o).unwrap().reason,
        RateExceeded
    );
}

#[test]
fn changing_focus_does_not_create_another_bucket() {
    let mut o = observation();
    o.focused = false;
    let mut limiter = create_rate_limiter(blocking()).unwrap();
    for _ in 0..15 {
        assert!(limiter.check(&o, Enforce).unwrap().allowed);
    }
    o.focused = true;
    assert!(!limiter.check(&o, Enforce).unwrap().allowed);
    o.focused = false;
    o.now = 8_000.0;
    assert!(limiter.check(&o, Enforce).unwrap().allowed);

    let loose = RateLimitConfig {
        capacity: 1.0,
        unfocused_multiplier: 2.0,
        ..blocking()
    };
    let mut limiter = create_rate_limiter(loose).unwrap();
    for allowed in [true, true, false] {
        assert_eq!(limiter.check(&o, Enforce).unwrap().allowed, allowed);
    }
}

#[test]
fn prompts_use_an_independent_burst_and_operation_allowance() {
    let mut limiter = create_rate_limiter(default_prompt_rate_limit_config()).unwrap();
    let mut o = observation();
    o.elapsed_since_start_ms = 0.0;
    for _ in 0..8 {
        assert!(limiter.check(&o, Enforce).unwrap().allowed);
    }
    assert_eq!(limiter.check(&o, Enforce).unwrap().reason, BurstExceeded);
    o.elapsed_since_start_ms = 3_000.0;
    for _ in 0..4 {
        assert!(limiter.check(&o, Enforce).unwrap().allowed);
    }
    assert_eq!(limiter.check(&o, Enforce).unwrap().reason, RateExceeded);
}

#[test]
fn zero_window_and_zero_capacity_have_different_meanings() {
    for action in [Flag, Ignore, Block] {
        let config = RateLimitConfig {
            action,
            capacity: 0.0,
            burst: RateBurstConfig {
                window_ms: 0.0,
                max_operations: 0,
                action: Block,
            },
            ..blocking()
        };
        let mut limiter = create_rate_limiter(config).unwrap();
        for now in [0.0, 120_000.0] {
            let o = RateLimitObservation {
                now,
                elapsed_since_start_ms: 0.0,
                ..observation()
            };
            let result = limiter.check(&o, Enforce).unwrap();
            assert_eq!(result.reason, RateExceeded);
            assert_eq!(result.action, action);
            assert_eq!(result.allowed, action != Block);
            assert_eq!(
                result.action.to_string(),
                serde_json::to_value(action).unwrap()
            );
        }
    }
}

#[test]
fn invalid_budget_does_not_replace_configuration_or_counters() {
    let mut c = blocking();
    c.burst.max_operations = 1;
    let mut limiter = create_rate_limiter(c).unwrap();
    let o = RateLimitObservation {
        elapsed_since_start_ms: 0.0,
        ..observation()
    };
    limiter.check(&o, Enforce).unwrap();
    for invalid in [-1.0, f64::NAN, f64::INFINITY] {
        for bad in [
            RateLimitConfig {
                capacity: invalid,
                ..c
            },
            RateLimitConfig {
                window_ms: invalid,
                ..c
            },
            RateLimitConfig {
                unfocused_multiplier: invalid,
                ..c
            },
            RateLimitConfig {
                burst: RateBurstConfig {
                    window_ms: invalid,
                    ..c.burst
                },
                ..c
            },
        ] {
            assert!(create_rate_limiter(bad).is_err());
            let state = create_rate_limit_state();
            let error = evaluate_rate_limit(&bad, &state, &o).unwrap_err();
            assert_eq!(error, RateLimitError::InvalidConfig);
            assert!(state.bursts.is_empty() && state.buckets.is_empty());
            assert_eq!(
                limiter.set_config(bad).unwrap_err(),
                RateLimitError::InvalidConfig
            );
        }
    }
    for bad in [
        RateLimitConfig {
            window_ms: 0.0,
            ..c
        },
        RateLimitConfig {
            unfocused_multiplier: 0.0,
            ..c
        },
        RateLimitConfig {
            burst: RateBurstConfig {
                max_operations: 1 << 53,
                ..c.burst
            },
            ..c
        },
    ] {
        let error = assert_rate_limit_config(&bad).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Rate limits require finite budgets in range and valid actions"
        );
    }
    let mut bad = serde_json::to_value(c).unwrap();
    for invalid in [serde_json::json!(-1), serde_json::json!(1.5)] {
        bad["burst"]["maxOperations"] = invalid;
        assert!(serde_json::from_value::<RateLimitConfig>(bad.clone()).is_err());
    }
    let mut bad = serde_json::to_value(c).unwrap();
    bad["action"] = "drop".into();
    assert!(serde_json::from_value::<RateLimitConfig>(bad).is_err());
    assert_eq!(limiter.config(), &c);
    assert_eq!(limiter.check(&o, Enforce).unwrap().reason, BurstExceeded);
}

#[test]
fn invalid_observation_does_not_charge_a_bucket_or_burst() {
    let mut limiter = create_rate_limiter(blocking()).unwrap();
    let o = RateLimitObservation {
        elapsed_since_start_ms: 0.0,
        ..observation()
    };
    for bad in [
        RateLimitObservation {
            operation: String::new(),
            ..o.clone()
        },
        RateLimitObservation {
            subject: String::new(),
            ..o.clone()
        },
        RateLimitObservation {
            lifecycle: String::new(),
            ..o.clone()
        },
        RateLimitObservation {
            elapsed_since_start_ms: -1.0,
            ..o.clone()
        },
        RateLimitObservation {
            elapsed_since_start_ms: f64::NAN,
            ..o.clone()
        },
        RateLimitObservation {
            now: f64::INFINITY,
            ..o.clone()
        },
    ] {
        let error = limiter.evaluate(&bad, Enforce).unwrap_err();
        assert_eq!(error, RateLimitError::InvalidObservation);
        assert_eq!(
            error.to_string(),
            "Rate observations require a subject, operation, lifecycle and finite clock"
        );
    }
    let state = limiter.evaluate(&o, Enforce).unwrap().state;
    assert_eq!(state.bursts.values().next().unwrap().count, 1);
    assert_eq!(state.buckets.values().next().unwrap().tokens, 59.0);
}
