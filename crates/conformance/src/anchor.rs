//! A correlated operation used to verify that a document remains live.

use serde_json::{Value, json};

/// Non-shell domain selected in the same order as the web scenarios.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorDomain {
    /// Read a reserved probe key.
    Storage,
    /// Read the current theme.
    Theme,
    /// Read the current public key, including signed-out state.
    Identity,
}

impl AnchorDomain {
    /// Bare domain to grant to the signed probe.
    pub fn domain(self) -> &'static str {
        match self {
            Self::Storage => "storage",
            Self::Theme => "theme",
            Self::Identity => "identity",
        }
    }

    /// Build the NAP request for a caller-selected correlation ID.
    pub fn request(self, id: &str) -> Value {
        match self {
            Self::Storage => json!({"type":"storage.get","id":id,"key":"conformance-anchor"}),
            Self::Theme => json!({"type":"theme.get","id":id}),
            Self::Identity => json!({"type":"identity.getPublicKey","id":id}),
        }
    }

    /// Response type correlated by this anchor.
    pub fn result_type(self) -> &'static str {
        match self {
            Self::Storage => "storage.get.result",
            Self::Theme => "theme.get.result",
            Self::Identity => "identity.getPublicKey.result",
        }
    }
}

/// Select storage, theme or identity from the host advertisement. A host
/// that only implements shell has no independent anchor.
///
/// ```
/// use kehto_conformance::pick_anchor;
/// let anchor = pick_anchor(&["identity", "theme"]).unwrap();
/// assert_eq!(anchor.request("read")["type"], "theme.get");
/// ```
pub fn pick_anchor(domains: &[impl AsRef<str>]) -> Option<AnchorDomain> {
    [
        AnchorDomain::Storage,
        AnchorDomain::Theme,
        AnchorDomain::Identity,
    ]
    .into_iter()
    .find(|anchor| {
        domains
            .iter()
            .any(|domain| domain.as_ref() == anchor.domain())
    })
}
