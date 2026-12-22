//! Evaluate each advertised domain independently and summarize inventory drift.

mod runner;
mod semantics;

use serde_json::{Value, json};

use crate::{
    CheckOutcome, CollectContext, DomainInventory, INVENTORY, ScenarioEvidence, fail, pass, skip,
    spec_gap,
};
use runner::DomainRun;

fn assessment(domain: &str, description: &str, count: usize, problems: &[Value]) -> CheckOutcome {
    if !problems.is_empty() {
        fail(format!("{} {domain} {description} failed", problems.len()))
            .with_diagnostics(json!(problems))
    } else if count == 0 {
        skip(format!("No {domain} {description} apply in this profile"))
    } else {
        pass(format!("{count} {domain} {description} passed"))
    }
}

fn all(evidence: &mut ScenarioEvidence, domain: &str, outcome: CheckOutcome) {
    for name in ["correlation", "semantics", "push"] {
        evidence.record(format!("{domain}/{name}"), outcome.clone());
    }
}

#[derive(Default)]
struct Catalog {
    selected: usize,
    missing: Vec<String>,
    unserved: Vec<String>,
    drift: Vec<String>,
    required: Vec<String>,
    comparisons: Vec<Value>,
    contradictions: Vec<Value>,
}

impl Catalog {
    fn inspect(&mut self, inventory: &DomainInventory, run: &DomainRun) {
        self.selected += 1;
        self.drift.extend(inventory.drift.iter().cloned());
        self.comparisons.extend(inventory.findings.clone());
        self.contradictions.extend(inventory.contradictions.clone());
        for finding in &inventory.findings {
            if finding["spec"] == "required" {
                let key = finding["field"].as_str().expect("inventory field");
                let mut responses = run
                    .replies
                    .values()
                    .filter(|reply| {
                        reply["type"] == finding["type"] && reply.get("error").is_none()
                    })
                    .peekable();
                if responses.peek().is_none() || responses.any(|reply| reply.get(key).is_none()) {
                    self.required
                        .push(format!("{} requires {key}", finding["type"]));
                }
            }
        }
        if !run.wire.is_empty() {
            self.unserved.push(inventory.domain.clone());
        }
    }

    fn fields(&self) -> CheckOutcome {
        let evidence = json!({
            "missingRequiredFields":self.required,
            "comparisonPackageFindings":self.comparisons,
            "contradictions":self.contradictions
        });
        if !self.required.is_empty() {
            return fail("Required fields were missing from successful native replies or no success was observed")
                .with_diagnostics(evidence);
        }
        if !self.contradictions.is_empty() {
            let names: Vec<_> = self
                .contradictions
                .iter()
                .filter_map(|row| row["type"].as_str())
                .collect();
            return spec_gap(format!(
                "The pinned wire tables and prose disagree on {}. Successful native replies require their data fields. The report retains the TypeScript package differences.",
                names.join(", ")
            )).with_diagnostics(evidence);
        }
        pass("Checked native fields against the pinned wire inventory").with_diagnostics(evidence)
    }

    fn finish(self, evidence: &mut ScenarioEvidence) {
        let count = self.selected;
        for (id, problems, ok, bad) in [
            (
                "catalog/advertised-domain-covered",
                &self.missing,
                "covered by the catalog",
                "Missing operation coverage",
            ),
            (
                "catalog/package-drift",
                &self.drift,
                "matched the pinned operation names",
                "Package operation drift",
            ),
            (
                "catalog/capability-truthfulness",
                &self.unserved,
                "serviced all requests",
                "Advertised domains failed to service requests",
            ),
        ] {
            let result = if !problems.is_empty() {
                fail(format!("{bad}: {}", problems.join(", "))).with_diagnostics(json!(problems))
            } else if count == 0 {
                skip("No advertised domain matched the filter")
            } else {
                pass(format!("{count} domains {ok}"))
            };
            evidence.record(id, result);
        }
        evidence.record(
            "catalog/package-field-drift",
            if count == 0 {
                skip("No advertised domain matched the filter")
            } else {
                self.fields()
            },
        );
    }
}

fn assess(
    inventory: &DomainInventory,
    run: &DomainRun,
    evidence: &mut ScenarioEvidence,
    catalog: &mut Catalog,
) {
    let domain = &inventory.domain;
    let coverage = run.coverage(inventory);
    if !coverage.tested || !coverage.drift.is_empty() {
        catalog.missing.push(domain.clone());
    }
    catalog.inspect(inventory, run);
    evidence.record(
        format!("{domain}/correlation"),
        assessment(
            domain,
            "request checks",
            coverage.operations.len(),
            &run.wire,
        ),
    );
    evidence.record(
        format!("{domain}/semantics"),
        assessment(
            domain,
            "semantic assertions",
            run.rules.len(),
            &run.semantic,
        ),
    );
    evidence.record(
        format!("{domain}/push"),
        assessment(domain, "push checks", run.deliveries, &run.push),
    );
    evidence.coverage.push(coverage);
}

pub(super) fn collect(ctx: &mut CollectContext<'_>) -> Result<ScenarioEvidence, String> {
    let mut evidence = ScenarioEvidence::default();
    let mut catalog = Catalog::default();
    for domain in &ctx.advertised.domains {
        if ctx.selected(domain) && !INVENTORY.iter().any(|entry| &entry.domain == domain) {
            catalog.missing.push(domain.clone());
        }
    }
    for inventory in INVENTORY.iter().filter(|row| row.domain != "shell") {
        let domain = &inventory.domain;
        if !ctx.selected(domain) {
            let detail = if ctx.advertised.domains.contains(domain) {
                format!("{domain} is outside the domain filter")
            } else {
                format!("{domain} is not advertised in this variant")
            };
            all(&mut evidence, domain, skip(detail));
            continue;
        }
        match DomainRun::collect(ctx, domain) {
            Ok(run) => assess(inventory, &run, &mut evidence, &mut catalog),
            Err(error) => {
                catalog.missing.push(domain.clone());
                catalog.unserved.push(domain.clone());
                all(&mut evidence, domain, fail(error));
            }
        }
    }
    catalog.finish(&mut evidence);
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CheckStatus, InventoryOperation, OperationCoverage};

    #[test]
    fn future_operations_and_optional_fields_stay_visible() {
        let mut inventory = INVENTORY
            .iter()
            .find(|row| row.domain == "theme")
            .unwrap()
            .clone();
        inventory.operations.push(InventoryOperation {
            message_type: "theme.future".into(),
            sources: vec!["spec".into()],
        });
        inventory.findings.push(json!({"type":"theme.get.result","field":"future","spec":"optional","package":"required"}));
        let mut run = DomainRun::default();
        let coverage = run.coverage(&inventory);
        assert!(
            coverage
                .drift
                .iter()
                .any(|message| message.contains("theme.future"))
        );
        let future = coverage.operations.last().unwrap();
        assert_eq!(future.status, CheckStatus::Skip);
        assert_eq!(future.coverage, OperationCoverage::Uncovered);
        let mut catalog = Catalog::default();
        catalog.inspect(&inventory, &run);
        assert_eq!(catalog.comparisons.len(), 1);
        assert!(catalog.required.is_empty());

        let upload = INVENTORY.iter().find(|row| row.domain == "upload").unwrap();
        run.wire
            .push(json!({"case":"upload/info","problem":"Missing correlated reply"}));
        catalog.inspect(upload, &run);
        assert_eq!(catalog.unserved, ["upload"]);
        assert!(
            catalog
                .required
                .iter()
                .any(|issue| issue.contains("requires info"))
        );
        assert!(
            catalog
                .required
                .iter()
                .any(|issue| issue.contains("requires status"))
        );
        assert_eq!(catalog.fields().status, CheckStatus::Fail);
    }
}
