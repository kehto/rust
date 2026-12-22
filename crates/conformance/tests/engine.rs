//! Public embedding API and the suite's own failure handling.

use std::{cell::RefCell, rc::Rc};

use kehto_conformance::*;
use serde_json::{Value, json};

#[derive(Default)]
struct Driver {
    events: Rc<RefCell<Vec<String>>>,
    fail_boot: bool,
}

impl ConformanceTarget for Driver {
    fn info(&self) -> TargetInfo {
        TargetInfo {
            name: "test driver".into(),
            packages: Default::default(),
        }
    }

    fn boot(&mut self, variant: TargetVariant) -> Result<Box<dyn TargetSession + '_>, String> {
        if self.fail_boot {
            return Err("unavailable".into());
        }
        self.events.borrow_mut().push(variant.id());
        Ok(Box::new(Session {
            events: self.events.clone(),
            active: false,
        }))
    }
}

struct Session {
    events: Rc<RefCell<Vec<String>>>,
    active: bool,
}

#[test]
fn hosts_without_a_legacy_gate_skip_the_firewall_scenario() {
    let mut driver = Driver::default();
    let report = run_conformance_with(
        &mut driver,
        RunOptions::default(),
        &[firewall_denial_scenario()],
        |_| {},
    )
    .unwrap();
    assert_eq!(report.summary.skip, 2);
    assert!(
        report
            .checks
            .iter()
            .all(|c| c.outcome.detail.contains("legacy Firewall"))
    );
}

impl TargetSession for Session {
    fn advertised(&self) -> Advertisement {
        Advertisement {
            domains: vec!["theme".into(), "inc".into()],
            services: Vec::new(),
        }
    }

    fn load_probe(&mut self, spec: &ProbeSpec) -> Result<ProbeEndpoint, String> {
        if spec.label.is_empty() {
            return Err("invalid endpoint".into());
        }
        if spec.manifest == ProbeManifest::RequiresTheme && !spec.grants.contains(&"theme".into()) {
            return Ok(ProbeEndpoint::Rejected("theme required".into()));
        }
        assert!(!self.active, "another scenario leaked an endpoint");
        self.active = true;
        Ok(ProbeEndpoint::Bound(FrameEvidence {
            artifact: String::new(),
            verified_hash: String::new(),
            srcdoc: String::new(),
            environment: self.advertised(),
            endpoint_id: None,
        }))
    }

    fn send(
        &mut self,
        endpoint: &str,
        envelope: &Value,
        options: &RunOptions,
    ) -> Vec<ProbeMessage> {
        assert!(self.active);
        assert_eq!(options.ready_timeout_ms, 2000);
        assert_eq!(options.settle_ms, 120);
        assert_eq!(envelope["type"], "theme.get");
        vec![ProbeMessage {
            endpoint: endpoint.into(),
            envelope: json!({"type":"theme.get.result","id":envelope["id"],"error":"no active theme"}),
        }]
    }

    fn destroy_endpoint(&mut self, _: &str) -> Vec<ProbeMessage> {
        self.active = false;
        Vec::new()
    }

    fn release_endpoints(&mut self) {
        self.events.borrow_mut().push("release".into());
        self.active = false;
    }
}

fn scenario(
    id: &str,
    collect: fn(&mut CollectContext<'_>) -> Result<ScenarioEvidence, String>,
) -> Scenario {
    Scenario {
        id: id.into(),
        shell: None,
        checks: vec![CheckDefinition {
            id: id.into(),
            title: id.into(),
            scope: CheckScope::NapSpec,
            severity: CheckSeverity::Error,
            domain: Some("theme".into()),
            authority: vec!["nap-theme".into()],
        }],
        collect,
    }
}

fn inspect(context: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    assert!(context.selected("theme"));
    assert!(!context.selected("inc"));
    assert!(!context.selected("identity"));
    assert!(context.control("unsupported", &Value::Null).is_none());
    assert!(context.trigger("unsupported", &Value::Null).is_none());
    assert_eq!(
        context.bind(&ProbeSpec::default()),
        Err("invalid endpoint".into())
    );
    context.bind(&ProbeSpec::new("probe", ["theme"]))?;
    let replies = context.send("probe", &json!({"type": "theme.get", "id": "t1"}));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].envelope["id"], "t1");
    assert!(context.destroy_endpoint("probe").is_empty());
    let mut facts = ScenarioEvidence::default();
    facts.record(
        "shape",
        pass("reply received").with_diagnostics(replies[0].envelope.clone()),
    );
    Ok(facts)
}

#[test]
fn fresh_sessions_capture_ordered_messages_and_release_between_scenarios() {
    let mut target = Driver::default();
    let mut updates = Vec::new();
    let mut scoped = scenario("present", |_| {
        let mut facts = ScenarioEvidence::default();
        facts.record(
            "present",
            spec_gap("Illustrative ambiguity in the test driver"),
        );
        Ok(facts)
    });
    scoped.shell = Some(ShellMode::ShellPresent);
    let options = RunOptions {
        domains: vec!["theme".into()],
        ..Default::default()
    };
    let run = run_conformance_with(
        &mut target,
        options,
        &[scenario("shape", inspect), scoped],
        |check| {
            updates.push(check.clone());
        },
    )
    .unwrap();
    assert_eq!(updates, run.checks);
    assert_eq!(
        run.summary,
        RunSummary {
            total: 4,
            pass: 2,
            spec_gap: 1,
            skip: 1,
            ..Default::default()
        }
    );
    assert!(run.ok);
    assert!(run.statement.contains("1 semantic spec-gap results"));
    assert_eq!(
        run.transcript
            .iter()
            .map(|line| line.seq)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(run.transcript[1].direction, WireDirection::ToNapplet);
    assert!(
        run.transcript
            .windows(2)
            .all(|pair| pair[0].at <= pair[1].at)
    );
    assert_eq!(run.transcript[2].variant, "full/shell-absent");
    assert_eq!(
        *target.events.borrow(),
        [
            "full/shell-present",
            "release",
            "release",
            "release",
            "full/shell-absent",
            "release",
            "release",
            "release",
        ]
    );
}

#[test]
fn failed_collection_and_missing_evidence_fail_without_contaminating_later_checks() {
    let refused = scenario("refused", |ctx| {
        ctx.bind(
            &ProbeSpec::new("needs-theme", ["storage"]).with_manifest(ProbeManifest::RequiresTheme),
        )?;
        Ok(ScenarioEvidence::default())
    });
    let missing = scenario("missing", |_| Ok(ScenarioEvidence::default()));
    let mut warning = scenario("warn", |_| {
        let mut facts = ScenarioEvidence::default();
        facts.record("warn", fail("reference drift"));
        Ok(facts)
    });
    warning.checks[0].severity = CheckSeverity::Warning;
    let run = run_conformance_with(
        &mut Driver::default(),
        RunOptions::default(),
        &[refused, missing, warning],
        |_| {},
    )
    .unwrap();
    assert!(!run.ok);
    assert_eq!(run.summary.error_failures, 4);
    assert_eq!(run.summary.fail, 6);
    assert!(
        run.statement
            .starts_with("NOT conformant: 4 error-severity checks failed")
    );
    assert!(
        run.checks[0]
            .outcome
            .detail
            .contains("needs-theme was refused: theme required")
    );
    assert_eq!(run.checks[1].outcome.detail, "No evidence for missing");
    assert_eq!(run.checks[2].outcome.detail, "reference drift");
}

#[test]
fn the_harness_identifies_a_boot_failure_before_scenarios_run() {
    let mut target = Driver {
        fail_boot: true,
        ..Default::default()
    };
    let error = run_conformance_with(&mut target, RunOptions::default(), &[], |_| {}).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Target failed to boot full/shell-present: unavailable"
    );
}

#[test]
fn strongest_coverage_counts_once_and_web_summary_is_reproducible() {
    let mut report: ConformanceRun = serde_json::from_str(include_str!("web/report.json")).unwrap();
    assert_eq!(summarize(&report.checks, &report.variants), report.summary);
    assert_eq!(conformance_statement(&report.summary), report.statement);
    let row = |request: &str, coverage| OperationResult {
        message_type: request.into(),
        direction: WireDirection::ToRuntime,
        sources: vec!["spec".into()],
        coverage,
        status: CheckStatus::Pass,
        cases: Vec::new(),
        note: None,
    };
    let domain = |kind| DomainCoverage {
        domain: "storage".into(),
        advertised: true,
        tested: true,
        authority_class: OperationCoverage::NapSpec,
        authority: Some("nap-storage".into()),
        operations: vec![
            row("storage.get", kind),
            row("storage.set", OperationCoverage::WireContract),
            row("storage.remove", OperationCoverage::SpecGap),
            row("storage.keys", OperationCoverage::Uncovered),
        ],
        drift: Vec::new(),
    };
    report.variants[0]
        .coverage
        .push(domain(OperationCoverage::NapSpec));
    report.variants[1]
        .coverage
        .push(domain(OperationCoverage::WireContract));
    let summary = summarize(&[], &report.variants);
    assert_eq!(summary.spec_operations, 1);
    assert_eq!(summary.wire_only_operations, 1);
    assert_eq!(summary.gap_operations, 1);
    assert!(conformance_statement(&summary).contains("(1 operations) remain"));
    let summary = RunSummary {
        total: 3,
        pass: 3,
        wire_only_operations: 4,
        spec_operations: 2,
        ..Default::default()
    };
    assert_eq!(
        conformance_statement(&summary),
        "NIP-5D core and selected NAP checks passed (3 passed, 0 warning-severity failures, 0 skipped); 2 operations exercised against a pinned NAP revision; 4 operations have wire-contract coverage only; no semantic spec gaps recorded. This is not a claim of full NAP conformance."
    );
}

#[test]
fn a_native_driver_can_use_the_default_windowless_admission() {
    let mut host = Driver::default();
    let mut session = host
        .boot(TargetVariant {
            profile: ConformanceProfile::Minimal,
            shell: ShellMode::ShellAbsent,
        })
        .unwrap();
    let spec = ProbeSpec::new("test", ["theme"]);
    assert!(session.load_rogue(&ProbePlan::default()).unwrap().is_none());
    assert!(
        session
            .load_faulted_probe(&spec, BootstrapFault::WindowMessage)
            .unwrap()
            .is_none()
    );
    let (_, window) = session.open_probe(&spec).unwrap();
    assert!(window.is_none());
}
