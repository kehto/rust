//! Boundary between the evidence collector and the host being tested.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ConformanceProfile, RunOptions, ShellMode, TargetInfo};

/// A fresh host configuration for one half of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetVariant {
    /// Service set under test.
    pub profile: ConformanceProfile,
    /// Optional environment enabled or omitted.
    pub shell: ShellMode,
}

impl TargetVariant {
    /// Stable identifier used in transcripts and check results.
    pub fn id(self) -> String {
        format!("{}/{}", self.profile.as_str(), self.shell.as_str())
    }
}

/// A host capable of booting both shell variants.
pub trait ConformanceTarget {
    /// Identification included in every report.
    fn info(&self) -> TargetInfo;

    /// Start a fresh instance, independent of all previous variants.
    fn boot(&mut self, variant: TargetVariant) -> Result<Box<dyn TargetSession + '_>, String>;
}

/// Domains and named services a session can expose to probes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Advertisement {
    /// Bare domain names.
    pub domains: Vec<String>,
    /// Service names visible to the profile.
    pub services: Vec<String>,
}

/// Signed manifest used for a probe. Each variant addresses a separate host decision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProbeManifest {
    /// Named applet with optional capabilities and no required domains.
    #[default]
    Named,
    /// The same name and bytes signed by a second publisher.
    SecondPublisher,
    /// A replaceable root applet without a `d` tag.
    Root,
    /// A snapshot without a `d` tag.
    Snapshot,
    /// A named applet requiring the deliberately ungranted theme domain.
    RequiresTheme,
}

/// Request to admit a known signed artifact with explicit host grants.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeSpec {
    /// Stable name used for the endpoint in the transcript.
    pub label: String,
    /// Choice of signed manifest and publisher.
    pub manifest: ProbeManifest,
    /// Explicit grants for this endpoint.
    pub grants: Vec<String>,
}

impl ProbeSpec {
    /// Prepare a named probe with the requested host grants.
    pub fn new(
        label: impl Into<String>,
        grants: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            label: label.into(),
            manifest: ProbeManifest::Named,
            grants: grants.into_iter().map(Into::into).collect(),
        }
    }

    /// Choose a different signed manifest while retaining the same grants.
    pub fn with_manifest(mut self, manifest: ProbeManifest) -> Self {
        self.manifest = manifest;
        self
    }
}

/// Host evidence for a loaded document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameEvidence {
    /// Original signed artifact as decoded HTML.
    pub artifact: String,
    /// Hash verified before bootstrap injection.
    pub verified_hash: String,
    /// Exact document prepared for the webview.
    pub srcdoc: String,
    /// Exact domains and services assigned to this document.
    pub environment: Advertisement,
    /// Authenticated endpoint id, when available.
    pub endpoint_id: Option<String>,
}

/// Result of an admission attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeEndpoint {
    /// Document was verified and its first successful hello was bound.
    Bound(FrameEvidence),
    /// The host refused admission before assigning any document.
    Rejected(String),
}

/// A response or push emitted by the host, including its intended recipient.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeMessage {
    /// Destination endpoint label.
    pub endpoint: String,
    /// JSON envelope emitted by the host.
    pub envelope: Value,
}

/// An actual host revocation in the order the shell reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevocationEvidence {
    /// Label of the retired probe.
    pub endpoint: String,
    /// Host-specific reason, retained for diagnostics.
    pub reason: String,
    /// DOM observation when a browser was attached. Native sessions omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_removed: Option<bool>,
}

/// The target's observable behavior in one variant.
///
/// The engine records traffic for each call to `send` and releases live
/// endpoints between scenarios. A non-browser target may leave `control`
/// unsupported for operations that need a real DOM.
pub trait TargetSession {
    /// Current profile capabilities, before any probe-specific narrowing.
    fn advertised(&self) -> Advertisement;

    /// Traffic observed during boot, before the first scenario. Timestamps
    /// start at boot. The engine assigns global sequence and variant ids.
    fn take_boot_transcript(&mut self) -> Vec<crate::TranscriptEntry> {
        Vec::new()
    }

    /// Verify the signed probe and bind the actual host's transport.
    fn load_probe(&mut self, spec: &ProbeSpec) -> Result<ProbeEndpoint, String>;

    /// Open a signed document for a user-defined plan. A native target may
    /// leave the optional window controller absent.
    fn open_probe(&mut self, spec: &ProbeSpec) -> Result<OpenedProbe, String> {
        Ok((self.load_probe(spec)?, None))
    }

    /// Load an unregistered sibling and run its send steps on its own port.
    /// A target without an isolated browser returns `None`.
    fn load_rogue(&mut self, _plan: &crate::ProbePlan) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// Commit one bootstrap fault before the signed fixture's real handoff.
    fn load_faulted_probe(
        &mut self,
        _spec: &ProbeSpec,
        _fault: crate::BootstrapFault,
    ) -> Result<Option<Value>, String> {
        Ok(None)
    }

    /// Bind host-assigned fixture data, such as a prior opaque session id.
    /// The actual request is recorded in the transcript after this step.
    fn prepare_request(
        &self,
        case: &crate::OperationCase,
        replies: &std::collections::BTreeMap<String, Value>,
    ) -> Value {
        case.request(replies)
    }

    /// Deliver one applet message and return all replies and pushes it caused.
    ///
    /// The target may use `ready_timeout_ms` and `settle_ms` when the transport
    /// is asynchronous. Synchronous targets finish when the queue drains.
    fn send(&mut self, endpoint: &str, envelope: &Value, options: &RunOptions)
    -> Vec<ProbeMessage>;

    /// Close one endpoint and return any resulting peer notifications.
    fn destroy_endpoint(&mut self, endpoint: &str) -> Vec<ProbeMessage>;

    /// Revocations since boot, oldest first. A target without an observer
    /// returns an empty history.
    fn revocations(&self) -> Vec<RevocationEvidence> {
        Vec::new()
    }

    /// Release every endpoint left behind by a scenario.
    fn release_endpoints(&mut self);

    /// Start a disposable instance with the legacy behavioral firewall.
    /// The mutable borrow excludes using the outer runtime during this test.
    /// Targets without a behavioral gate omit this method.
    fn open_legacy_firewall(&mut self) -> Option<Box<dyn TargetSession + '_>> {
        None
    }

    /// Host-only instrumentation. `None` marks a control the target does not offer.
    fn control(&mut self, _name: &str, _payload: &Value) -> Option<Value> {
        None
    }

    /// Trigger a deterministic backend event and return its actual delivery list.
    /// Unsupported controls are distinguishable from an observed empty delivery.
    fn trigger(&mut self, _name: &str, _payload: &Value) -> Option<Vec<ProbeMessage>> {
        None
    }

    /// Release a variant's resources before booting the next one.
    fn dispose(&mut self) {
        self.release_endpoints();
    }
}

/// Admission evidence and an optional isolated test window.
pub type OpenedProbe = (ProbeEndpoint, Option<Box<dyn crate::ProbeWindow>>);
