//! Migration coverage for the policy, content and storage behavior of the web legacy entry.
use kehto_rate_limit::RateLimitError;
use kehto_rate_limit::legacy::*;
use serde_json::json;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

fn request() -> Observation {
    Observation {
        napplet: "chat".into(),
        op_class: "relay:write".into(),
        focused: true,
        now: 1_000_000.0,
        ..Default::default()
    }
}

fn blocking(capacity: f64) -> RateLimit {
    RateLimit {
        capacity,
        window_ms: 60_000.0,
        action: Action::Block,
    }
}

fn delete_matcher() -> ContentMatcher {
    ContentMatcher {
        op_class: Some("relay:write".into()),
        kinds: Some(vec![5.0]),
        min_size: Some(100.0),
        focused: Some(true),
        max_ms_since_focus_gain: Some(500.0),
        ..ContentMatcher::new("delete-spam", Action::Block)
    }
}

#[test]
fn replacing_a_policy_preserves_other_rates_and_leaves_prior_configs_unchanged() {
    let c = default_config();
    let op = set_rate_limit(&c, "chat", "relay:write", blocking(1.0));
    let global = set_global_rate(&op, "chat", blocking(2.0));
    let other = set_rate_limit(&global, "chat", "storage:write", blocking(0.0));
    let allowed = set_policy(&other, "chat", NappletPolicy::Allow);
    let next = set_policy(&allowed, "chat", NappletPolicy::Deny);
    assert!(c.napplets.is_empty());
    assert_eq!(global.napplets["chat"].rate_limits.len(), 1);
    assert_eq!(allowed.napplets["chat"].policy, Some(NappletPolicy::Allow));
    assert_eq!(next.napplets["chat"].policy, Some(NappletPolicy::Deny));
    assert_eq!(next.napplets["chat"].global_rate, Some(blocking(2.0)));
    assert_eq!(
        next.napplets["chat"].rate_limits["relay:write"],
        blocking(1.0)
    );
    assert_eq!(
        next.napplets["chat"].rate_limits["storage:write"],
        blocking(0.0)
    );
    assert_eq!(deserialize(&serialize(&next)), next);
    assert_eq!(to_key("chat", "relay:write"), "chat:relay:write");
}

#[test]
fn predicates_require_every_observation_and_the_first_match_wins() {
    let c = add_matcher(&default_config(), delete_matcher());
    let c = add_matcher(&c, ContentMatcher::new("audit", Action::Flag));
    let o = Observation {
        kind: Some(5),
        size: Some(100),
        ms_since_focus_gain: Some(500.0),
        ..request()
    };
    let matched = evaluate(&c, &create_state(), &o).unwrap();
    assert_eq!(matched.rule_id, "matcher:delete-spam");
    assert_eq!(matched.decision, Decision::Reject);
    for other in [
        Observation {
            op_class: "relay:read".into(),
            ..o.clone()
        },
        Observation {
            kind: None,
            ..o.clone()
        },
        Observation {
            kind: Some(1),
            ..o.clone()
        },
        Observation {
            size: None,
            ..o.clone()
        },
        Observation {
            size: Some(99),
            ..o.clone()
        },
        Observation {
            focused: false,
            ..o.clone()
        },
        Observation {
            ms_since_focus_gain: None,
            ..o.clone()
        },
        Observation {
            ms_since_focus_gain: Some(501.0),
            ..o.clone()
        },
    ] {
        let result = evaluate(&c, &create_state(), &other).unwrap();
        assert_eq!(result.rule_id, "matcher:audit");
        assert_eq!(result.decision, Decision::Pass);
        assert!(result.new_state.buckets.is_empty());
    }
}

#[test]
fn missing_startup_time_skips_counting_and_a_negative_value_counts_as_startup() {
    let c = default_config();
    let skipped = evaluate(&c, &create_state(), &request()).unwrap();
    assert!(skipped.new_state.bursts.is_empty());
    let o = Observation {
        init_elapsed_ms: Some(-1.0),
        ..request()
    };
    let charged = evaluate(&c, &skipped.new_state, &o).unwrap();
    assert_eq!(charged.new_state.bursts["chat"].count, 1);
    assert_eq!(charged.new_state.buckets["chat:relay:write"].tokens, 58.0);
    let invalid = Observation {
        init_elapsed_ms: Some(f64::NAN),
        ..request()
    };
    assert_eq!(
        evaluate(&c, &create_state(), &invalid),
        Err(RateLimitError::InvalidObservation)
    );
}

#[test]
fn malformed_nested_values_restore_the_entire_default_config() {
    let c = add_matcher(
        &set_policy(&default_config(), "chat", NappletPolicy::Ask),
        delete_matcher(),
    );
    let s = serialize(&c);
    assert_eq!(deserialize(&s), c);
    for text in [
        "",
        "not-json",
        "null",
        "[]",
        "{}",
        r#"{"napplets":{},"matchers":[]}"#,
    ] {
        assert_eq!(deserialize(text), default_config());
    }
    for (field, invalid) in [
        ("/matchers/0/kinds", json!(["5"])),
        ("/matchers/0/opClass", json!(null)),
        ("/matchers/0/minSize", json!("bad")),
        ("/matchers/0/action", json!("drop")),
        ("/napplets/chat/policy", json!(null)),
        ("/napplets/chat/policy", json!("pass")),
        (
            "/napplets/chat/rateLimits",
            json!({"relay:write": {"capacity": 4}}),
        ),
        ("/burstGuard/windowMs", json!("3000")),
        ("/burstGuard/maxOps", json!(null)),
        ("/defaultRate/action", json!("pass")),
        ("/unfocusedMultiplier", json!(false)),
    ] {
        let mut raw = serde_json::to_value(&c).unwrap();
        *raw.pointer_mut(field).unwrap() = invalid;
        assert_eq!(deserialize(&raw.to_string()), default_config(), "{field}");
    }
}

#[test]
fn a_budget_change_only_notifies_after_validation_and_keeps_counters() {
    let called = Arc::new(AtomicUsize::new(0));
    let observer = called.clone();
    let mut adapter = create_firewall_state(None).with_mutation_observer(move || {
        observer.fetch_add(1, Ordering::SeqCst);
    });
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let error = adapter.set_unfocused_multiplier(bad).unwrap_err();
        assert_eq!(
            error.to_string(),
            "unfocusedMultiplier must be a finite number above zero"
        );
    }
    let guard = BurstGuard {
        window_ms: 5_000.0,
        max_ops: 1.0,
        action: Action::Block,
    };
    for window_ms in [-1.0, f64::NAN, f64::INFINITY] {
        let error = adapter
            .set_burst_guard(BurstGuard { window_ms, ..guard })
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "burstGuard.windowMs must be a finite number of zero or more"
        );
    }
    let error = adapter
        .set_burst_guard(BurstGuard {
            max_ops: (1u64 << 53) as f64,
            ..guard
        })
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "burstGuard.maxOps must be a non-negative safe integer"
    );
    assert_eq!(called.load(Ordering::SeqCst), 0);
    assert_eq!(adapter.get_config(), &default_config());
    let o = Observation {
        init_elapsed_ms: Some(0.0),
        init_key: Some("w".into()),
        ..request()
    };
    adapter.set_global_rate("chat", blocking(4.0));
    adapter.set_rate_limit("chat", "relay:write", blocking(1.0));
    adapter.set_unfocused_multiplier(0.5).unwrap();
    adapter.add_matcher(delete_matcher());
    adapter.set_policy("chat", NappletPolicy::Allow);
    assert_eq!(adapter.evaluate(&o).unwrap().decision, Decision::Pass);
    adapter.set_burst_guard(guard).unwrap();
    assert_eq!(called.load(Ordering::SeqCst), 6);
    assert_eq!(adapter.evaluate(&o).unwrap().rule_id, "burst");
    adapter.reset_init_budget("w");
    adapter.reset_init_budget("w");
    let next = adapter.evaluate(&o).unwrap();
    assert_eq!(next.rule_id, "rate:opclass");
    assert_eq!(next.decision, Decision::Reject);
    adapter
        .set_burst_guard(BurstGuard {
            window_ms: 0.0,
            max_ops: 0.0,
            ..guard
        })
        .unwrap();
    assert_eq!(adapter.evaluate(&o).unwrap().rule_id, "rate:opclass");
    let invalid = Observation {
        op_class: String::new(),
        ..request()
    };
    assert!(adapter.evaluate(&invalid).is_err());
    adapter.persist();
    adapter.load();
    assert_eq!(adapter.get_config().unfocused_multiplier, 0.5);
    adapter.clear();
    assert_eq!(adapter.get_config(), &default_config());
    assert_eq!(adapter.evaluate(&o).unwrap().decision, Decision::Pass);
}

#[derive(Clone, Default)]
struct Storage {
    raw: Arc<Mutex<Option<String>>>,
    fail: bool,
}

impl FirewallPersistence for Storage {
    fn persist(&mut self, serialized: &str) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("write failed"));
        }
        *self.raw.lock().unwrap() = Some(serialized.to_owned());
        Ok(())
    }

    fn load(&mut self) -> io::Result<Option<String>> {
        if self.fail {
            return Err(io::Error::other("read failed"));
        }
        Ok(self.raw.lock().unwrap().clone())
    }
}

#[test]
fn persisted_zero_capacity_survives_reload_but_spent_tokens_are_local() {
    let mut store = Storage::default();
    let mut original = create_firewall_state(Some(Box::new(store.clone())));
    original.set_rate_limit("chat", "storage:write", blocking(0.0));
    original.set_rate_limit("chat", "relay:write", blocking(1.0));
    original.load();
    let o = request();
    assert_eq!(original.evaluate(&o).unwrap().decision, Decision::Pass);
    assert_eq!(store.load().unwrap(), None);
    original.persist();
    let saved = store.load().unwrap().unwrap();
    assert!(!saved.contains("buckets"));
    assert!(!saved.contains("bursts"));
    original.load();
    assert_eq!(original.evaluate(&o).unwrap().decision, Decision::Reject);
    let mut restored = create_firewall_state(Some(Box::new(store.clone())));
    restored.load();
    assert_eq!(restored.get_config(), original.get_config());
    assert_eq!(restored.evaluate(&o).unwrap().decision, Decision::Pass);
    for adapter in [&mut original, &mut restored] {
        for now in [0.0, 120_000.0] {
            let storage = Observation {
                op_class: "storage:write".into(),
                now,
                ..request()
            };
            assert_eq!(
                adapter.evaluate(&storage).unwrap().decision,
                Decision::Reject
            );
        }
    }
    restored.clear();
    assert_eq!(store.load().unwrap().as_deref(), Some(""));
    original.load();
    assert_ne!(original.get_config(), &default_config());
    store.persist("invalid").unwrap();
    original.load();
    assert_eq!(original.get_config(), &default_config());
}

#[test]
fn storage_failures_are_best_effort() {
    let failed = Storage {
        fail: true,
        ..Default::default()
    };
    let mut adapter = create_firewall_state(Some(Box::new(failed)));
    adapter.set_policy("chat", NappletPolicy::Ask);
    adapter.persist();
    assert_eq!(
        adapter.evaluate(&request()).unwrap().decision,
        Decision::Prompt
    );
    adapter.load();
    assert_eq!(adapter.get_config(), &default_config());
    adapter.clear();
    assert_eq!(
        adapter.evaluate(&request()).unwrap().decision,
        Decision::Pass
    );
}

#[test]
fn allowed_app_with_no_matching_override_still_uses_the_default_rate() {
    let c = FirewallConfig {
        default_rate: blocking(1.0),
        ..default_config()
    };
    let c = set_policy(&c, "chat", NappletPolicy::Allow);
    let c = add_matcher(&c, ContentMatcher::new("prompt-only", Action::Block));
    let first = evaluate(&c, &create_state(), &request()).unwrap();
    assert_eq!(first.rule_id, "rate:default");
    assert_eq!(first.decision, Decision::Pass);
    let next = evaluate(&c, &first.new_state, &request()).unwrap();
    assert_eq!(next.rule_id, "rate:default");
    assert_eq!(next.decision, Decision::Reject);
}
