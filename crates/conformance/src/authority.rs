//! Pinned protocol documents and comparison package.

use std::{collections::BTreeMap, sync::LazyLock};

use serde::{Deserialize, Serialize};

/// NIP-5D PR 2303 head used by the projection probes.
pub const NIP5D_REF: &str = "c56ab13d448b9995db58885813e9901569a96218";
/// Revision of the merged NAP contracts.
pub const NAPS_MASTER: &str = "005a70fd3e3f80f8221219c298c3a74170735b82";
/// Published TypeScript package used for the wire inventory.
pub const NAP_PACKAGE_VERSION: &str = "0.45.1";
/// Published envelope package used by the comparison suite.
pub const CORE_PACKAGE_VERSION: &str = "0.46.0";
/// Version of the engine creating new runs.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The pinned sources for the built-in scenarios. Each result references these by id.
pub static AUTHORITY: LazyLock<BTreeMap<String, AuthorityRef>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../fixtures/authority.json"))
        .expect("checked authority data")
});

/// A NAP, NIP or package revision used by the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityRef {
    /// Key of this entry in the authority map.
    pub id: String,
    /// Name of the contract or package.
    pub title: String,
    /// Repository in owner/name form.
    pub repo: String,
    /// Commit or exact package tag.
    #[serde(rename = "ref")]
    pub revision: String,
    /// File inside the repository.
    pub path: String,
    /// Draft or merged at the time the catalog was captured.
    pub status: String,
    /// Pull request carrying a draft, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u32>,
}

/// Give a report reader a link to the exact source behind an assertion.
///
/// ```
/// use kehto_conformance::{AUTHORITY, authority_url, NAPS_MASTER};
/// assert!(authority_url(&AUTHORITY["nap-theme"]).contains(NAPS_MASTER));
/// ```
pub fn authority_url(source: &AuthorityRef) -> String {
    if source.id == "nap-package" {
        let version = source.revision.trim_start_matches("@napplet/nap@");
        return format!("https://www.npmjs.com/package/@napplet/nap/v/{version}");
    }
    format!(
        "https://github.com/{}/blob/{}/{}",
        source.repo, source.revision, source.path
    )
}
