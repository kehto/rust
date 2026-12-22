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
