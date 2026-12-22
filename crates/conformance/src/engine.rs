//! Scenario lifecycle and aggregation. A missing observation never passes a check.

use std::{collections::BTreeMap, fmt, time::Instant};

use serde_json::Value;

use crate::{
    AUTHORITY, Advertisement, CheckDefinition, CheckOutcome, CheckResult, CheckStatus,
    ConformanceRun, ConformanceTarget, DomainCoverage, ENGINE_VERSION, EngineInfo,
    OperationCoverage, ProbeEndpoint, ProbeMessage, ProbeSpec, RunOptions, RunSummary, ShellMode,
    Tap, TargetSession, TargetVariant, TranscriptEntry, VariantResult, WireDirection, fail, skip,
};

/// An error before the scenario collector could run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceHarnessError(pub String);

impl fmt::Display for ConformanceHarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConformanceHarnessError {}

/// One collection pass shared by its checks.
#[derive(Clone)]
pub struct Scenario {
    /// Stable group identifier.
    pub id: String,
    /// Restrict to one shell variant. `None` runs both.
    pub shell: Option<ShellMode>,
    /// Definitions evaluated in order.
    pub checks: Vec<CheckDefinition>,
    /// Interact with the target and assess the resulting evidence.
    pub collect: fn(&mut CollectContext<'_>) -> Result<ScenarioEvidence, String>,
}

/// Evidence-dependent outcomes for a scenario.
#[derive(Clone, Debug, Default)]
pub struct ScenarioEvidence {
    /// Results indexed by check id. Missing entries fail the corresponding check.
    pub outcomes: BTreeMap<String, CheckOutcome>,
    /// Operation rows for domain checks.
    pub coverage: Vec<DomainCoverage>,
}

impl ScenarioEvidence {
    /// Associate an outcome with its declared check.
    pub fn record(&mut self, id: impl Into<String>, outcome: CheckOutcome) {
        self.outcomes.insert(id.into(), outcome);
    }
}

/// The observable host boundary for a running scenario.
pub struct CollectContext<'a> {
    /// Currently active variant.
    pub variant: TargetVariant,
    /// Session's complete advertised surface.
    pub advertised: &'a Advertisement,
    /// User-selected domain and timing controls.
    pub options: &'a RunOptions,
    session: &'a mut dyn TargetSession,
    transcript: &'a mut Vec<TranscriptEntry>,
    start: Instant,
}

impl CollectContext<'_> {
    /// Pick a non-shell domain independently of the requested catalog filter.
    pub fn anchor(&self) -> Option<crate::AnchorDomain> {
        crate::pick_anchor(&self.advertised.domains)
    }

    /// Is this domain available and selected by the user?
    pub fn selected(&self, domain: &str) -> bool {
        self.advertised.domains.iter().any(|name| name == domain)
            && (self.options.domains.is_empty()
                || self.options.domains.iter().any(|name| name == domain))
    }

    /// Ask the host to admit a signed probe.
    pub fn load_probe(&mut self, spec: &ProbeSpec) -> Result<ProbeEndpoint, String> {
        self.session.load_probe(spec)
    }

    /// Admit a probe that the scenario expects to load successfully.
    pub fn bind(&mut self, spec: &ProbeSpec) -> Result<crate::FrameEvidence, String> {
        match self.load_probe(spec)? {
            ProbeEndpoint::Bound(frame) => Ok(frame),
            ProbeEndpoint::Rejected(reason) => Err(format!("{} was refused: {reason}", spec.label)),
        }
    }

    /// Resolve a fixture request from previous replies and target-specific identifiers.
    pub fn prepare_request(
        &self,
        item: &crate::OperationCase,
        replies: &BTreeMap<String, Value>,
    ) -> Value {
        self.session.prepare_request(item, replies)
    }

    /// Deliver a request and record the replies, including pushes to peers.
    pub fn send(&mut self, endpoint: &str, envelope: &Value) -> Vec<ProbeMessage> {
        self.record(endpoint, WireDirection::ToRuntime, envelope);
        let deliveries = self.session.send(endpoint, envelope, self.options);
        self.capture(deliveries)
    }

    /// Tear down an endpoint and record resulting peer notifications.
    pub fn destroy_endpoint(&mut self, endpoint: &str) -> Vec<ProbeMessage> {
        let deliveries = self.session.destroy_endpoint(endpoint);
        self.capture(deliveries)
    }

    /// Host revocations in observation order, including previous scenarios.
    pub fn revocations(&self) -> Vec<crate::RevocationEvidence> {
        self.session.revocations()
    }

    /// Collect evidence from an isolated legacy-firewall session. The outer
    /// session keeps its own endpoints, permission state and service data.
    pub fn with_legacy_firewall<T>(
        &mut self,
        collect: impl FnOnce(&mut CollectContext<'_>) -> T,
    ) -> Option<T> {
        let mut scoped = self.session.open_legacy_firewall()?;
        let advertised = scoped.advertised();
        let result = collect(&mut CollectContext {
            variant: self.variant,
            advertised: &advertised,
            options: self.options,
            session: scoped.as_mut(),
            transcript: self.transcript,
            start: self.start,
        });
        scoped.dispose();
        Some(result)
    }

    /// Use a target's optional named control without exposing host handles to the applet.
    pub fn control(&mut self, name: &str, payload: &Value) -> Option<Value> {
        self.session.control(name, payload)
    }

    /// Trigger a backend event and record all pushes it generated.
    pub fn trigger(&mut self, name: &str, payload: &Value) -> Option<Vec<ProbeMessage>> {
        let messages = self.session.trigger(name, payload)?;
        Some(self.capture(messages))
    }

    /// Append real host-originated traffic collected outside a request, such as a push.
    pub fn capture(&mut self, deliveries: Vec<ProbeMessage>) -> Vec<ProbeMessage> {
        for delivery in &deliveries {
            self.record(
                &delivery.endpoint,
                WireDirection::ToNapplet,
                &delivery.envelope,
            );
        }
        deliveries
    }

    fn record(&mut self, endpoint: &str, direction: WireDirection, envelope: &Value) {
        self.transcript.push(TranscriptEntry {
            seq: self.transcript.len() + 1,
            at: self.start.elapsed().as_secs_f64() * 1000.0,
            variant: self.variant.id(),
            endpoint: endpoint.into(),
            direction,
            tap: Tap::Host,
            envelope: envelope.clone(),
            withheld: None,
            receivers: None,
        });
    }
}

/// Recompute summary counts, using the strongest evidence for each operation across variants.
pub fn summarize(checks: &[CheckResult], variants: &[VariantResult]) -> RunSummary {
    let mut summary = RunSummary {
        total: checks.len(),
        ..RunSummary::default()
    };
    for check in checks {
        match check.outcome.status {
            CheckStatus::Pass => summary.pass += 1,
            CheckStatus::Fail => summary.fail += 1,
            CheckStatus::Skip => summary.skip += 1,
            CheckStatus::SpecGap => summary.spec_gap += 1,
        }
        summary.error_failures += usize::from(check.is_error());
    }
    let mut best = BTreeMap::new();
    for variant in variants {
        for domain in &variant.coverage {
            for op in &domain.operations {
                let key = (&domain.domain, &op.message_type);
                let current = best.entry(key).or_insert(OperationCoverage::Uncovered);
                *current = op.coverage.max(*current);
            }
        }
    }
    for coverage in best.values() {
        match coverage {
            OperationCoverage::NapSpec => summary.spec_operations += 1,
            OperationCoverage::WireContract => summary.wire_only_operations += 1,
            OperationCoverage::SpecGap => summary.gap_operations += 1,
            OperationCoverage::Uncovered => {}
        }
    }
    summary
}

/// Return the reference suite's scope statement, including warnings and outstanding gaps.
pub fn conformance_statement(summary: &RunSummary) -> String {
    let s = summary;
    let gap = if s.gap_operations != 0 || s.spec_gap != 0 {
        format!(
            "{} semantic spec-gap results ({} operations) remain",
            s.spec_gap, s.gap_operations
        )
    } else {
        "no semantic spec gaps recorded".into()
    };
    let scope = format!(
        "{} operations exercised against a pinned NAP revision; {} operations have wire-contract coverage only; {gap}",
        s.spec_operations, s.wire_only_operations
    );
    if s.error_failures > 0 {
        format!(
            "NOT conformant: {} error-severity checks failed ({} failed, {} passed, {} skipped). {scope}.",
            s.error_failures, s.fail, s.pass, s.skip
        )
    } else {
        format!(
            "NIP-5D core and selected NAP checks passed ({} passed, {} warning-severity failures, {} skipped); {scope}. This is not a claim of full NAP conformance.",
            s.pass, s.fail, s.skip
        )
    }
}

fn evaluate(
    scenario: &Scenario,
    context: &mut CollectContext<'_>,
    checks: &mut Vec<CheckResult>,
    on_check: &mut dyn FnMut(&CheckResult),
) -> Vec<DomainCoverage> {
    let mut evidence = ScenarioEvidence::default();
    let fallback = if let Some(mode) = scenario.shell.filter(|mode| *mode != context.variant.shell)
    {
        Some(skip(format!("Applies to {} variants only", mode.as_str())))
    } else {
        match (scenario.collect)(context) {
            Ok(collected) => {
                evidence = collected;
                None
            }
            Err(error) => Some(fail(format!("Collecting evidence threw: {error}"))),
        }
    };
    for definition in &scenario.checks {
        let outcome = evidence
            .outcomes
            .remove(&definition.id)
            .or_else(|| fallback.clone())
            .unwrap_or_else(|| fail(format!("No evidence for {}", definition.id)));
        let result = CheckResult {
            definition: definition.clone(),
            outcome,
            variant: context.variant.id(),
        };
        on_check(&result);
        checks.push(result);
    }
    context.session.release_endpoints();
    evidence.coverage
}

/// Run a caller-selected catalog, reporting each result before the next check.
///
/// Boot errors abort the run. A collection error fails only the current
/// scenario, so later checks still contribute evidence.
pub fn run_conformance_with(
    target: &mut dyn ConformanceTarget,
    options: RunOptions,
    scenarios: &[Scenario],
    mut on_check: impl FnMut(&CheckResult),
) -> Result<ConformanceRun, ConformanceHarnessError> {
    execute(target, options, scenarios, &mut on_check)
}

fn execute(
    target: &mut dyn ConformanceTarget,
    options: RunOptions,
    scenarios: &[Scenario],
    on_check: &mut dyn FnMut(&CheckResult),
) -> Result<ConformanceRun, ConformanceHarnessError> {
    let started_at = format!("{:.3}", jiff::Timestamp::now());
    let start = Instant::now();
    let mut checks = Vec::new();
    let mut variants = Vec::new();
    let mut transcript = Vec::new();
    for shell in [ShellMode::ShellPresent, ShellMode::ShellAbsent] {
        let variant = TargetVariant {
            profile: options.profile,
            shell,
        };
        let boot_at = start.elapsed().as_secs_f64() * 1000.0;
        let mut session = target.boot(variant).map_err(|error| {
            ConformanceHarnessError(format!("Target failed to boot {}: {error}", variant.id()))
        })?;
        for mut entry in session.take_boot_transcript() {
            entry.seq = transcript.len() + 1;
            entry.variant = variant.id();
            entry.at += boot_at;
            transcript.push(entry);
        }
        let advertised = session.advertised();
        let mut context = CollectContext {
            variant,
            advertised: &advertised,
            options: &options,
            session: &mut *session,
            transcript: &mut transcript,
            start,
        };
        let mut coverage = Vec::new();
        for scenario in scenarios {
            coverage.extend(evaluate(scenario, &mut context, &mut checks, on_check));
        }
        session.dispose();
        variants.push(VariantResult {
            id: variant.id(),
            profile: variant.profile,
            shell,
            advertised_domains: advertised.domains,
            advertised_services: advertised.services,
            coverage,
        });
    }
    let summary = summarize(&checks, &variants);
    Ok(ConformanceRun {
        schema: 1,
        engine: EngineInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: ENGINE_VERSION.into(),
        },
        target: target.info(),
        authority: AUTHORITY.clone(),
        profile: options.profile,
        domains: options.domains,
        started_at,
        duration_ms: start.elapsed().as_millis() as u64,
        variants,
        checks,
        transcript,
        ok: summary.error_failures == 0,
        statement: conformance_statement(&summary),
        summary,
    })
}
