//! Built-in conformance scenarios for host, projection and domain semantics.

use serde::Deserialize;
use serde_json::Value;

use crate::{
    CheckDefinition, CheckOutcome, CollectContext, Scenario, ScenarioEvidence, fail, pass, skip,
};

mod core;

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
    scenario("nip5d-wire", core::wire)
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
