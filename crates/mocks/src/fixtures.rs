//! Data captured from the MIT-licensed web toolkit. See `scripts/capture.mjs`.

use crate::{mock_event_id, mock_pubkey, mock_signature};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Web mock epoch (2026-01-01 at midnight UTC).
pub const MOCK_EPOCH_SECONDS: u64 = 1_767_225_600;

/// The domains sharing the environment's in-memory event store.
pub const MOCK_SOCIAL_DOMAINS: [&str; 6] =
    ["common", "count", "identity", "lists", "outbox", "relay"];

/// Domains provided by the shell, runtime and persistence adapter.
pub const MOCK_SHELL_RUNTIME_DOMAINS: [&str; 3] = ["shell", "storage", "inc"];

/// A revision of napplet/naps used for this domain.
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
pub struct NapSpecRef {
    /// Identifier such as NAP-RELAY.
    pub nap: String,
    /// Merged or draft status at the pinned revision.
    pub status: String,
    /// The branch or pull request category.
    pub source: String,
    /// Draft pull request number.
    pub pr: Option<u32>,
    /// Commit identifier in napplet/naps.
    pub sha: String,
    /// Protocol document path in napplet/naps.
    pub path: String,
}

/// Who handles traffic for a domain.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MockDomainKind {
    /// Built-in runtime route replaced by a mock handler.
    Service,
    /// Domain that requires explicit registration and a grant.
    Extension,
    /// A host adapter providing storage.
    Adapter,
    /// Protocol owned by the runtime or shell itself.
    RuntimeOwned,
}

/// Metadata, exact inbound names, and permitted asynchronous pushes.
#[derive(Debug, Deserialize, Clone)]
pub struct MockDomainEntry {
    /// Bare domain name.
    pub domain: String,
    /// Routing category.
    pub kind: MockDomainKind,
    /// The specification revision checked for this mock.
    pub spec: NapSpecRef,
    /// Service version, absent for domains served by the runtime.
    pub version: Option<String>,
    /// Human-readable web service description, when present.
    pub description: Option<String>,
    /// Exact inbound request types.
    pub routes: Vec<String>,
    /// Extension types eligible for asynchronous delivery.
    pub pushes: Vec<String>,
}

/// Registry sorted by domain. A row is descriptive and never grants access.
///
/// ```
/// use kehto_mocks::find_mock_domain;
/// assert_eq!(find_mock_domain("relay").unwrap().spec.pr, Some(2));
/// ```
pub static MOCK_NAP_REGISTRY: LazyLock<Vec<MockDomainEntry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("fixtures/registry.json")).expect("bundled mock registry")
});

/// Look up a registry entry by exact wire domain.
pub fn find_mock_domain(domain: &str) -> Option<&'static MockDomainEntry> {
    MOCK_NAP_REGISTRY.iter().find(|row| row.domain == domain)
}

/// Compute available environment names, preserving registry order and removing duplicates.
pub fn mock_shell_environment_domains(entries: &[MockDomainEntry]) -> Vec<String> {
    let mut names = MOCK_SHELL_RUNTIME_DOMAINS.map(String::from).to_vec();
    for row in entries {
        if row.kind != MockDomainKind::RuntimeOwned && !names.contains(&row.domain) {
            names.push(row.domain.clone());
        }
    }
    names
}

/// Web seed fixtures, indexed by the original exported constant name.
pub static FIXTURES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("fixtures/constants.json")).expect("bundled mock constants")
});

/// Account metadata, follows, relay lists and notes.
pub static MOCK_EVENTS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("fixtures/events.json")).expect("bundled mock events")
});

/// Replaceable lists that supplement the account seed events.
pub static MOCK_LIST_EVENTS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("fixtures/list_events.json")).expect("bundled list events")
});

/// Complete seed event set, in web store insertion order.
pub static MOCK_STORE_EVENTS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    MOCK_EVENTS
        .iter()
        .chain(MOCK_LIST_EVENTS.iter())
        .cloned()
        .collect()
});

/// Look up a mock account by name or hexadecimal key.
pub fn find_mock_account(name: &str) -> Option<&'static Value> {
    FIXTURES["MOCK_ACCOUNTS"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == name || a["pubkey"] == name)
}

/// Test a lower-case hexadecimal identifier of a known length.
pub fn is_hex(value: &str, length: usize) -> bool {
    !value.is_empty()
        && value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Resolve a fixture account, preserving an explicit signed-out identity.
pub fn resolve_mock_user(name: Option<&str>) -> String {
    let name = name.unwrap_or("alice");
    if name.is_empty() || is_hex(name, 64) {
        name.to_owned()
    } else {
        mock_pubkey(name)
    }
}

/// Build a synthetic event. Its stable ID and signature are suitable for fixture assertions.
pub fn build_mock_event(label: &str, fields: &Value) -> Value {
    json!({
        "id": mock_event_id(label), "pubkey": fields["pubkey"],
        "created_at": fields["created_at"].as_u64().unwrap_or(MOCK_EPOCH_SECONDS),
        "kind": fields["kind"], "tags": fields["tags"].as_array().cloned().unwrap_or_default(),
        "content": fields["content"].as_str().unwrap_or_default(), "sig": mock_signature(label)
    })
}

/// Fixture images used by file and transfer mocks.
pub fn linux_distros() -> &'static [Value] {
    FIXTURES["LINUX_DISTROS"]
        .as_array()
        .expect("bundled image list")
}

/// Find a fixture by ID, filename, info hash or SHA-256 digest.
pub fn find_linux_distro(key: &str) -> Option<&'static Value> {
    linux_distros().iter().find(|item| {
        ["id", "fileName", "infoHash", "sha256"]
            .iter()
            .any(|field| {
                item[field]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(key))
            })
    })
}

/// Match every whitespace-separated term in the distro name, version and filename.
pub fn search_linux_distros(query: &str) -> Vec<&'static Value> {
    let query = query.to_lowercase();
    linux_distros()
        .iter()
        .filter(|item| {
            let text = ["distro", "version", "fileName"]
                .map(|k| item[k].as_str().unwrap_or_default())
                .join(" ")
                .to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        })
        .collect()
}
