//! Terminal, JSON and JUnit serialization of an existing report.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

use crate::{CheckResult, CheckSeverity, CheckStatus, ConformanceRun, authority_url};

/// Formats accepted by `kehto conformance --reporter`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReporterName {
    /// One block per variant and the summary.
    #[default]
    Pretty,
    /// The complete schema-1 result with transcript.
    Json,
    /// XML with one test suite per shell variant.
    Junit,
}

/// Every reporter accepted by the CLI.
pub const REPORTERS: [ReporterName; 3] = [
    ReporterName::Pretty,
    ReporterName::Json,
    ReporterName::Junit,
];

impl ReporterName {
    /// Name accepted by the CLI.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pretty => "pretty",
            Self::Json => "json",
            Self::Junit => "junit",
        }
    }
}

/// Render a report with a final newline, preserving its original verdict.
///
/// ```
/// use kehto_conformance::{ConformanceRun, ReporterName, format_report};
/// fn publish_report(run: &ConformanceRun) -> String {
///     format_report(run, ReporterName::Junit)
/// }
/// ```
pub fn format_report(run: &ConformanceRun, reporter: ReporterName) -> String {
    match reporter {
        ReporterName::Pretty => format_pretty(run),
        ReporterName::Json => format_json(run),
        ReporterName::Junit => format_junit(run),
    }
}

/// Serialize the complete result, including every captured envelope.
pub fn format_json(run: &ConformanceRun) -> String {
    let mut json = serde_json::to_string_pretty(run).expect("serializable result model");
    json.push('\n');
    json
}

fn pretty_check(check: &CheckResult) -> String {
    let def = &check.definition;
    let mark = match check.outcome.status {
        CheckStatus::Pass => "PASS",
        CheckStatus::Fail => "FAIL",
        CheckStatus::Skip => "SKIP",
        CheckStatus::SpecGap => "GAP ",
    };
    let severity =
        if check.outcome.status == CheckStatus::Fail && def.severity == CheckSeverity::Warning {
            " (warning)"
        } else {
            ""
        };
    format!(
        "  {mark} {} [{}]{severity} {}",
        def.id,
        def.scope.as_str(),
        check.outcome.detail
    )
}

/// Include source links for failures and specification gaps in the terminal report.
pub fn format_pretty(run: &ConformanceRun) -> String {
    let domains = if run.domains.is_empty() {
        String::new()
    } else {
        format!(", domains {}", run.domains.join(", "))
    };
    let mut out = format!(
        "{}@{} against {} (profile {}{domains})\n",
        run.engine.name,
        run.engine.version,
        run.target.name,
        run.profile.as_str()
    );
    for variant in &run.variants {
        let advertised = variant.advertised_domains.join(", ");
        let list = if advertised.is_empty() {
            "(none)"
        } else {
            &advertised
        };
        writeln!(out, "\n{}: advertised {list}", variant.id).expect("infallible write to String");
        for check in run
            .checks
            .iter()
            .filter(|check| check.variant == variant.id)
        {
            writeln!(out, "{}", pretty_check(check)).expect("infallible write to String");
        }
    }
    let mut cited = Vec::new();
    for check in &run.checks {
        if matches!(
            check.outcome.status,
            CheckStatus::Fail | CheckStatus::SpecGap
        ) {
            for id in &check.definition.authority {
                if !cited.contains(&id) {
                    cited.push(id);
                }
            }
        }
    }
    if !cited.is_empty() {
        out.push_str("\nAuthority for failures and gaps:\n");
        for id in cited {
            if let Some(source) = run.authority.get(id) {
                writeln!(out, "  {id}: {} {}", source.status, authority_url(source))
                    .expect("infallible write to String");
            }
        }
    }
    let s = &run.summary;
    writeln!(
        out,
        "\n{} checks: {} pass, {} fail ({} error), {} skip, {} spec-gap\n{}",
        s.total, s.pass, s.fail, s.error_failures, s.skip, s.spec_gap, run.statement
    )
    .expect("infallible write to String");
    out
}

// XML 1.0 disallows control characters even in escaped element text.
fn xml(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}

fn junit_case(out: &mut String, check: &CheckResult) {
    let def = &check.definition;
    let scope = def.scope.as_str();
    write!(
        out,
        "    <testcase classname=\"{}.{scope}\" name=\"{}\">",
        xml(&check.variant),
        xml(&def.id)
    )
    .expect("infallible write to String");
    let detail = xml(&check.outcome.detail);
    match check.outcome.status {
        CheckStatus::Pass => {}
        CheckStatus::Fail => {
            let body = xml(&serde_json::to_string_pretty(&check.outcome.diagnostics)
                .expect("serializable JSON diagnostics"));
            if check.is_error() {
                write!(
                    out,
                    "\n      <failure message=\"{detail}\" type=\"{scope}\">{body}</failure>\n    "
                )
                .expect("infallible write to String");
            } else {
                write!(
                    out,
                    "\n      <system-err>warning: {detail}\n{body}</system-err>\n    "
                )
                .expect("infallible write to String");
            }
        }
        CheckStatus::Skip | CheckStatus::SpecGap => {
            let label = if check.outcome.status == CheckStatus::SpecGap {
                format!("spec-gap ({}): ", xml(&def.authority.join(" ")))
            } else {
                String::new()
            };
            write!(out, "\n      <skipped message=\"{label}{detail}\"/>\n    ")
                .expect("infallible write to String");
        }
    }
    out.push_str("</testcase>\n");
}

fn property(out: &mut String, indent: usize, name: &str, value: &str) {
    writeln!(
        out,
        "{:indent$}<property name=\"{}\" value=\"{}\"/>",
        "",
        xml(name),
        xml(value)
    )
    .expect("infallible write to String");
}

/// Render gaps as skipped cases and warnings as diagnostic output in JUnit XML.
pub fn format_junit(run: &ConformanceRun) -> String {
    let summary = &run.summary;
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    writeln!(out, "<testsuites name=\"kehto-conformance\" tests=\"{}\" failures=\"{}\" errors=\"0\" skipped=\"{}\">",
        summary.total, summary.error_failures, summary.skip + summary.spec_gap).expect("infallible write to String");
    out.push_str("  <properties>\n");
    property(
        &mut out,
        4,
        "engine",
        &format!("{}@{}", run.engine.name, run.engine.version),
    );
    property(&mut out, 4, "profile", run.profile.as_str());
    property(&mut out, 4, "spec-gap", &summary.spec_gap.to_string());
    property(&mut out, 4, "statement", &run.statement);
    for source in run.authority.values() {
        property(
            &mut out,
            4,
            &format!("authority.{}", source.id),
            &format!("{} {}", source.status, authority_url(source)),
        );
    }
    out.push_str("  </properties>\n");
    for variant in &run.variants {
        let checks: Vec<_> = run
            .checks
            .iter()
            .filter(|check| check.variant == variant.id)
            .collect();
        let failures = checks.iter().filter(|check| check.is_error()).count();
        let gaps = checks
            .iter()
            .filter(|check| check.outcome.status == CheckStatus::SpecGap)
            .count();
        let skipped = gaps
            + checks
                .iter()
                .filter(|check| check.outcome.status == CheckStatus::Skip)
                .count();
        writeln!(out, "  <testsuite name=\"kehto-conformance.{}\" tests=\"{}\" failures=\"{failures}\" errors=\"0\" skipped=\"{skipped}\">", xml(&variant.id), checks.len()).expect("infallible write to String");
        out.push_str("    <properties>\n");
        property(
            &mut out,
            6,
            "advertised-domains",
            &variant.advertised_domains.join(" "),
        );
        property(&mut out, 6, "spec-gap", &gaps.to_string());
        out.push_str("    </properties>\n");
        for check in checks {
            junit_case(&mut out, check);
        }
        out.push_str("  </testsuite>\n");
    }
    out.push_str("</testsuites>\n");
    out
}
