use super::{LlmCredentialHeader, LlmProviderProtocol};
use serde::Deserialize;
use std::sync::LazyLock;

/// A configuration starting point from kehto/web. The host chooses which
/// endpoints to enable and how to obtain credentials and supported models.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmProviderPreset {
    /// Stable host selection key.
    pub id: String,
    /// Label for a host picker.
    pub label: String,
    /// HTTP dialect.
    pub protocol: LlmProviderProtocol,
    /// Suggested URL, possibly a template or an empty custom URL.
    pub base_url: String,
    /// Override for the credential header.
    pub credential_header: Option<LlmCredentialHeader>,
    /// Whether this preset normally needs a key.
    pub requires_credential: bool,
    /// Whether this preset targets a local service by default.
    pub local: bool,
    /// Provider documentation.
    pub docs_url: String,
    /// Model examples, independent of availability at the selected endpoint.
    pub example_models: Vec<String>,
    /// Optional model-list route relative to the endpoint.
    pub models_path: Option<String>,
}

/// Provider picker examples captured by `tests/llm/web.mjs` from kehto/web at cce65053.
/// Always obtain the user's endpoint choice before sending a prompt.
pub static LLM_PROVIDER_PRESETS: LazyLock<Vec<LlmProviderPreset>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("presets.json")).expect("bundled model presets")
});
