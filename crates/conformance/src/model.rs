//! The schema-1 result shared with Kehto's web conformance reporters.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AuthorityRef;

/// Which deterministic service set to boot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConformanceProfile {
    /// Built-in identity, storage, INC and theme.
    Minimal,
    /// All domains in the selected target.
    #[default]
    Full,
}

impl ConformanceProfile {
    /// Value used by the command line and report format.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Full => "full",
        }
    }
}

/// Each profile runs twice so the suite can detect a dependency on readiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShellMode {
    /// Include the optional shell environment.
    ShellPresent,
    /// Expose granted domains without shell readiness.
    ShellAbsent,
}

impl ShellMode {
    /// Stable label in a variant identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ShellPresent => "shell-present",
            Self::ShellAbsent => "shell-absent",
        }
    }
}

/// The result of one check in one variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    /// Evidence satisfies the assertion.
    Pass,
    /// The observed behavior violates the assertion.
    Fail,
    /// The check does not apply or the target cannot observe it.
    Skip,
    /// A named upstream decision is missing or contradictory.
    SpecGap,
}

/// Only error-severity failures make the CLI exit with status 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckSeverity {
    /// A failing check invalidates the run.
    Error,
    /// Report a failure without failing the run.
    Warning,
}

/// What gives a check its authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckScope {
    /// Artifact, projection and transport requirements.
    Nip5dCore,
    /// A specific NAP's semantics.
    NapSpec,
    /// Message type, direction and correlation.
    WireContract,
    /// Additional Kehto host policy.
    KehtoPolicy,
    /// Fixture and package inventory integrity.
    Catalog,
}

impl CheckScope {
    /// Stable label shared by text and XML reporters.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nip5dCore => "nip5d-core",
            Self::NapSpec => "nap-spec",
            Self::WireContract => "wire-contract",
            Self::KehtoPolicy => "kehto-policy",
            Self::Catalog => "catalog",
        }
    }
}

/// One direction of the authenticated message channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireDirection {
    /// A request or notification to the host.
    #[serde(rename = "napplet->runtime")]
    ToRuntime,
    /// A host response or push to a napplet.
    #[serde(rename = "runtime->napplet")]
    ToNapplet,
}

/// Where a message was observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tap {
    /// Inside the sandbox.
    Frame,
    /// At the runtime boundary.
    Host,
}

/// Captured message, including deliberately malformed probes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    /// One-based order across both variants.
    pub seq: usize,
    /// Milliseconds since the run began.
    pub at: f64,
    /// Variant identifier.
    pub variant: String,
    /// Host-assigned endpoint identifier.
    pub endpoint: String,
    /// Which side sent the message.
    pub direction: WireDirection,
    /// Where the message was recorded.
    pub tap: Tap,
    /// Exact JSON delivered across the boundary.
    pub envelope: Value,
    /// Whether a frame probe withheld this message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withheld: Option<bool>,
    /// Number of installed receivers when the frame sent this message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receivers: Option<usize>,
}

/// A stable check definition before the target runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckDefinition {
    /// Stable selection key, for example `storage/semantics`.
    pub id: String,
    /// Short description for report readers.
    pub title: String,
    /// Source of the assertion.
    pub scope: CheckScope,
    /// Effect on the overall verdict.
    pub severity: CheckSeverity,
    /// Owning NAP domain when applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Keys into the report's authority map.
    pub authority: Vec<String>,
}

/// Evaluation of a check before adding its definition and variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckOutcome {
    /// Observed status.
    pub status: CheckStatus,
    /// Short explanation of the result.
    pub detail: String,
    /// Optional machine-readable evidence for this result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Value>,
}

impl CheckOutcome {
    /// Attach explicit evidence without changing the verdict.
    pub fn with_diagnostics(mut self, evidence: Value) -> Self {
        self.diagnostics = Some(evidence);
        self
    }
}

/// Record a successful observation.
pub fn pass(detail: impl Into<String>) -> CheckOutcome {
    CheckOutcome {
        status: CheckStatus::Pass,
        detail: detail.into(),
        diagnostics: None,
    }
}

/// Record a violation. The definition determines its severity.
pub fn fail(detail: impl Into<String>) -> CheckOutcome {
    CheckOutcome {
        status: CheckStatus::Fail,
        detail: detail.into(),
        diagnostics: None,
    }
}

/// Explain why a check is inapplicable or unobservable.
pub fn skip(detail: impl Into<String>) -> CheckOutcome {
    CheckOutcome {
        status: CheckStatus::Skip,
        detail: detail.into(),
        diagnostics: None,
    }
}

/// Name an unresolved decision in the pinned specification and the bounded policy used.
pub fn spec_gap(detail: impl Into<String>) -> CheckOutcome {
    CheckOutcome {
        status: CheckStatus::SpecGap,
        detail: detail.into(),
        diagnostics: None,
    }
}

/// A check joined to its outcome and variant. Both sub-objects are flat on the wire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Static definition shared across variants.
    #[serde(flatten)]
    pub definition: CheckDefinition,
    /// Evidence-dependent result.
    #[serde(flatten)]
    pub outcome: CheckOutcome,
    /// Variant identifier.
    pub variant: String,
}

impl CheckResult {
    /// Does this check change the run's exit status?
    pub fn is_error(&self) -> bool {
        self.outcome.status == CheckStatus::Fail && self.definition.severity == CheckSeverity::Error
    }
}

/// Highest level of evidence for an operation. Ordered from weakest to strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OperationCoverage {
    /// No probe ran for this operation.
    Uncovered,
    /// A missing semantic decision prevents testing.
    SpecGap,
    /// The wire shape and correlation were checked.
    WireContract,
    /// A specific semantic assertion ran against a pinned revision.
    NapSpec,
}

/// One operation in the coverage matrix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationResult {
    /// Message discriminant.
    #[serde(rename = "type")]
    pub message_type: String,
    /// Direction being exercised.
    pub direction: WireDirection,
    /// Whether the spec, package, or both define the message.
    pub sources: Vec<String>,
    /// Strongest assertion exercised.
    pub coverage: OperationCoverage,
    /// Worst outcome across the operation's cases.
    pub status: CheckStatus,
    /// Stable fixture case identifiers.
    pub cases: Vec<String>,
    /// Explanation of any spec gap or harness limitation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Per-domain operation matrix for a single variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCoverage {
    /// Bare domain name.
    pub domain: String,
    /// Was the domain advertised by the target?
    pub advertised: bool,
    /// Did a runnable case pass?
    pub tested: bool,
    /// Strongest level of evidence for this domain.
    pub authority_class: OperationCoverage,
    /// Owning authority id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authority: Option<String>,
    /// One row per inventoried operation.
    pub operations: Vec<OperationResult>,
    /// Divergences between fixture, package and specification.
    pub drift: Vec<String>,
}

/// Summary counts derived by the engine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    /// Evaluated checks across all variants.
    pub total: usize,
    /// Passing checks.
    pub pass: usize,
    /// Failures of either severity.
    pub fail: usize,
    /// Inapplicable or unobservable checks.
    pub skip: usize,
    /// Checks blocked by a specification decision.
    pub spec_gap: usize,
    /// Failures that make the run unsuccessful.
    pub error_failures: usize,
    /// Distinct operations with wire-only coverage.
    pub wire_only_operations: usize,
    /// Distinct operations with semantic assertions.
    pub spec_operations: usize,
    /// Distinct operations blocked by an upstream decision.
    pub gap_operations: usize,
}

/// One fresh instance of the target and its advertised surface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantResult {
    /// Profile and shell mode joined by a slash.
    pub id: String,
    /// Profile requested by the caller.
    pub profile: ConformanceProfile,
    /// Whether the environment exchange was available.
    pub shell: ShellMode,
    /// Available domains before domain filtering.
    pub advertised_domains: Vec<String>,
    /// Named services visible to this profile.
    pub advertised_services: Vec<String>,
    /// Results for selected domains.
    pub coverage: Vec<DomainCoverage>,
}

/// The implementation that produced a report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// Engine identifier.
    pub name: String,
    /// Engine version.
    pub version: String,
}

/// Runtime and component versions exercised by a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetInfo {
    /// Name of the target.
    pub name: String,
    /// Package names and versions, if known.
    pub packages: BTreeMap<String, String>,
}

/// A schema-1 conformance report, suitable for archiving or rerendering.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConformanceRun {
    /// Schema version, currently 1.
    pub schema: u32,
    /// Suite name and version.
    pub engine: EngineInfo,
    /// Runtime identification.
    pub target: TargetInfo,
    /// All specification references cited in this run.
    pub authority: BTreeMap<String, AuthorityRef>,
    /// Selected profile.
    pub profile: ConformanceProfile,
    /// Requested domain filter. Empty includes every advertised domain.
    pub domains: Vec<String>,
    /// UTC start instant in RFC 3339.
    pub started_at: String,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// Advertised surface and operation coverage for each variant.
    pub variants: Vec<VariantResult>,
    /// Evaluated assertions in execution order.
    pub checks: Vec<CheckResult>,
    /// Wire evidence in chronological order.
    pub transcript: Vec<TranscriptEntry>,
    /// Derived counts.
    pub summary: RunSummary,
    /// True exactly when no error-severity check failed.
    pub ok: bool,
    /// Scope statement shared across reporters.
    pub statement: String,
}

/// Options applied to both shell variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOptions {
    /// Full by default.
    pub profile: ConformanceProfile,
    /// Domain filter, independent of the core and shell checks.
    pub domains: Vec<String>,
    /// Maximum wait for a probe response, in milliseconds.
    pub ready_timeout_ms: u64,
    /// Observation window for negative checks, in milliseconds.
    pub settle_ms: u64,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            profile: ConformanceProfile::Full,
            domains: Vec::new(),
            ready_timeout_ms: 2000,
            settle_ms: 120,
        }
    }
}
