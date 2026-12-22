//! Built-in conformance scenarios for host, projection and domain semantics.

use serde::Deserialize;
use serde_json::Value;

use crate::{
    CheckDefinition, CheckOutcome, CollectContext, Scenario, ScenarioEvidence, fail, pass, skip,
};

mod core;
mod wire;

#[derive(Deserialize)]
struct CheckRow {
    scenario: String,
    #[serde(flatten)]
    definition: CheckDefinition,
}

fn scenario(
    id: &str,
    collect: fn(&mut CollectContext<'_>) -> Result<ScenarioEvidence, String>,
) -> Scenario {
    let checks = include_str!("../../fixtures/checks.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<CheckRow>(line).expect("pinned web check definition"))
        .filter(|row| row.scenario == id)
        .map(|row| row.definition)
        .collect();
    Scenario {
        id: id.into(),
        shell: None,
        checks,
        collect,
    }
}

fn valid_theme(theme: &Value) -> bool {
    ["background", "text", "primary"]
        .iter()
        .all(|field| theme["colors"][field].is_string())
}

fn assess(observed: bool, success: &str, failure: &str) -> CheckOutcome {
    if observed {
        pass(success)
    } else {
        fail(failure)
    }
}

fn browser(observations: &Option<Value>, key: &str, success: &str, failure: &str) -> CheckOutcome {
    match observations {
        Some(observed) => assess(observed[key] == true, success, failure),
        None => skip("Requires a browser observation. Use kehto conformance --browser."),
    }
}

/// Signed artifact, admission, frame policy, projection and bootstrap checks.
pub fn nip5d_load_scenario() -> Scenario {
    scenario("nip5d-load", core::load)
}

/// Identity binding, silence on malformed traffic and independent domain access.
pub fn nip5d_wire_scenario() -> Scenario {
    scenario("nip5d-wire", wire::collect)
}

/// Presence, readiness, local support queries and environment scoping.
pub fn shell_scenario() -> Scenario {
    scenario("shell", core::shell)
}

mod inc;

/// INC identities, exact topics, broadcasts and channel teardown.
pub fn inc_scenario() -> Scenario {
    scenario("inc", inc::collect)
}

mod domains;

/// Correlation, semantic checks and push lifetimes for every selected domain.
pub fn domains_scenario() -> Scenario {
    scenario("domains", domains::collect)
}

mod isolation;

/// Required broadcasts, denied capabilities and endpoint teardown.
pub fn isolation_scenario() -> Scenario {
    scenario("isolation", isolation::isolation)
}

/// Denial by an explicit firewall policy before dispatch.
pub fn firewall_denial_scenario() -> Scenario {
    scenario("firewall-denial", isolation::firewall)
}

/// Standard checks in web execution order. Each variant receives fresh endpoints.
pub static SCENARIOS: std::sync::LazyLock<Vec<Scenario>> = std::sync::LazyLock::new(|| {
    vec![
        nip5d_load_scenario(),
        nip5d_wire_scenario(),
        shell_scenario(),
        domains_scenario(),
        inc_scenario(),
        isolation_scenario(),
        firewall_denial_scenario(),
    ]
});

/// Evaluate both shell variants against every built-in scenario.
///
/// ```
/// # #[cfg(feature = "kehto")] {
/// use kehto_conformance::{create_kehto_target, run_conformance, RunOptions};
/// let run = run_conformance(&mut create_kehto_target(), RunOptions::default())?;
/// assert_eq!(run.variants.len(), 2);
/// # }
/// # Ok::<(), kehto_conformance::ConformanceHarnessError>(())
/// ```
pub fn run_conformance(
    target: &mut dyn crate::ConformanceTarget,
    options: crate::RunOptions,
) -> Result<crate::ConformanceRun, crate::ConformanceHarnessError> {
    crate::run_conformance_with(target, options, &SCENARIOS, |_| {})
}
