//! Replays the built web package's decisions and its complete counter snapshots.

use kehto_rate_limit::{
    RateLimitConfig, RateLimitMode, RateLimitObservation, RateLimitResult, create_rate_limiter,
    default_prompt_rate_limit_config, default_rate_limit_config,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    operations: RateLimitConfig,
    prompts: RateLimitConfig,
    config: RateLimitConfig,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Step {
    Evaluate {
        input: RateLimitObservation,
        mode: RateLimitMode,
        result: RateLimitResult,
    },
    Retire {
        retired: [String; 2],
    },
    SetConfig {
        config: RateLimitConfig,
    },
}

#[test]
fn replay_web_limiter() {
    let v: Vectors = serde_json::from_str(include_str!("web.json")).unwrap();
    assert_eq!(v.operations, default_rate_limit_config());
    assert_eq!(v.prompts, default_prompt_rate_limit_config());
    let mut limiter = create_rate_limiter(v.config).unwrap();
    for step in v.steps {
        match step {
            Step::Evaluate {
                input,
                mode,
                result,
            } => {
                let actual = limiter.evaluate(&input, mode).unwrap();
                assert_eq!(actual, result);
                assert_eq!(actual.action.to_string(), result.action.as_str());
                assert_eq!(actual.reason.to_string(), result.reason.as_str());
            }
            Step::Retire {
                retired: [subject, lifecycle],
            } => {
                limiter.retire(&subject, &lifecycle);
            }
            Step::SetConfig { config } => limiter.set_config(config).unwrap(),
        }
    }
}

#[derive(Deserialize)]
struct LegacyVectors {
    persisted: String,
    steps: Vec<LegacyStep>,
    ranges: Vec<LegacyRange>,
}

#[derive(Deserialize)]
struct LegacyRange {
    #[serde(rename = "maxOps")]
    max_ops: f64,
    error: String,
}

#[derive(Deserialize)]
struct LegacyStep {
    input: kehto_rate_limit::legacy::Observation,
    result: kehto_rate_limit::legacy::EvaluateResult,
}

#[test]
fn replay_web_legacy_settings_and_decisions() {
    use kehto_rate_limit::legacy::{
        create_state, default_config, deserialize, evaluate, serialize,
    };
    let raw: serde_json::Value = serde_json::from_str(include_str!("web.json")).unwrap();
    let v: LegacyVectors = serde_json::from_value(raw["legacy"].clone()).unwrap();
    let config = deserialize(&v.persisted);
    assert_ne!(config, default_config());
    assert_eq!(config, deserialize(&serialize(&config)));
    for range in v.ranges {
        let mut saved: serde_json::Value = serde_json::from_str(&v.persisted).unwrap();
        saved["burstGuard"]["maxOps"] = range.max_ops.into();
        let loaded = deserialize(&saved.to_string());
        assert_eq!(loaded.napplets, config.napplets);
        let denied = evaluate(&loaded, &create_state(), &v.steps[0].input).unwrap();
        assert_eq!(denied.rule_id, "policy:deny");
        let error = evaluate(&loaded, &create_state(), &v.steps[2].input).unwrap_err();
        assert_eq!(error.to_string(), range.error);
    }
    let mut counters = create_state();
    for step in v.steps {
        let result = evaluate(&config, &counters, &step.input).unwrap();
        assert_eq!(result, step.result);
        counters = result.new_state;
    }
}
