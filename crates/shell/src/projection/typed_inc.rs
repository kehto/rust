//! A host-selected Web value model for INC.

use super::{
    BrowserRemoteSource, NappletCompatOptions, ProjectionError, VerifiedArtifact,
    admitted_document, render_namespace,
};

/// Self-contained ES module for the trusted parent or its dedicated worker.
///
/// Call `prepareIncMessage(message, maxPayloadBytes)` on an authenticated
/// port's structured clone. It validates routing fields and measures the
/// payload independently of the sender. Pass only `envelope` through JSON.
/// Lend `payload` (absent when undefined) and `payloadBytes` to
/// [`kehto_runtime::IncRuntime::handle_projected_message`]. Attach a payload
/// only when its delivery callback supplies one. Do not transfer a backing
/// store or allow code to mutate the snapshot between recipients.
pub const WEB_INC_JS: &str = include_str!("inc.js");

/// Opt in to typed arrays nested in otherwise JSON-shaped INC values.
///
/// Select this only for endpoints whose trusted router can deliver the
/// complete structured clone. The standard [`crate::ShellBridge`] accepts
/// JSON. Use [`WEB_INC_JS`] with the standalone runtime for typed delivery.
/// This setting neither grants the INC domain nor changes any operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypedInc(u32);

impl Default for TypedInc {
    fn default() -> Self {
        Self(kehto_runtime::INC_MAX_PAYLOAD_BYTES as u32)
    }
}

impl TypedInc {
    /// Set a shared payload ceiling. Zero and the 32-bit overflow sentinel
    /// are reserved. The default ceiling is one MiB.
    pub fn new(max_payload_bytes: u32) -> Option<Self> {
        (1..u32::MAX)
            .contains(&max_payload_bytes)
            .then_some(Self(max_payload_bytes))
    }

    /// Use the same byte ceiling for the binding, adapter and router.
    pub fn max_payload_bytes(self) -> u32 {
        self.0
    }

    /// Render a binding with this value model and exact host grants.
    pub fn render_prelude(
        self,
        domains: &[String],
        options: &NappletCompatOptions,
    ) -> Result<String, ProjectionError> {
        render_namespace(domains, options, Some(self))
    }

    /// Assemble the same checked document as
    /// [`super::prepare_napplet_srcdoc_with_options`] with typed INC enabled.
    /// Pass an empty source slice for the isolated network policy.
    pub fn prepare_srcdoc(
        self,
        artifact: &VerifiedArtifact,
        domains: &[String],
        sources: &[BrowserRemoteSource],
        options: &NappletCompatOptions,
    ) -> Result<String, ProjectionError> {
        admitted_document(artifact, sources)?.with_namespace(domains, options, Some(self))
    }
}
