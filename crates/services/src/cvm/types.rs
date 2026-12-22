use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// CVM failures the shell can report without disclosing provider credentials.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum CvmTransportError {
    /// Malformed JSON-RPC or invalid correlation.
    #[error("invalid message")]
    InvalidMessage,
    /// Malformed envelope parameters.
    #[error("invalid request")]
    InvalidRequest,
    /// A duration is outside the protocol's bounds.
    #[error("invalid timeout")]
    InvalidTimeout,
    /// The host has a lower timeout ceiling.
    #[error("timeout out of policy")]
    TimeoutOutOfPolicy,
    /// An optional operation is unavailable.
    #[error("unsupported method")]
    UnsupportedMethod,
    /// A requested announcement kind is unsupported.
    #[error("unsupported kind")]
    UnsupportedKind,
    /// Resolution produced no operational relay.
    #[error("server not found")]
    ServerNotFound,
    /// The accepted deadline elapsed.
    #[error("relay timeout")]
    RelayTimeout,
    /// MCP initialization failed.
    #[error("initialization failed")]
    InitializationFailed,
    /// A close or local cancellation ended the operation.
    #[error("session closed")]
    SessionClosed,
    /// The host has no compatible payment handler.
    #[error("payment required")]
    PaymentRequired,
    /// The caller prohibited settlement or the host lacks an allowance.
    #[error("payment denied")]
    PaymentDenied,
    /// Authorization or admission failed.
    #[error("policy denied")]
    PolicyDenied,
    /// The registry does not contain this local label.
    #[error("family not found")]
    FamilyNotFound,
    /// The tool identity failed verification.
    #[error("schema mismatch")]
    SchemaMismatch,
    /// The selected provider is unreachable.
    #[error("provider unavailable")]
    ProviderUnavailable,
    /// The requested registry cache mode is unavailable.
    #[error("cache policy denied")]
    CachePolicyDenied,
    /// The provider returned an MCP error on a registry operation.
    #[error("{0}")]
    Remote(String),
}

/// Result of a host-side ContextVM operation.
pub type CvmResult<T> = Result<T, CvmTransportError>;

/// Remote server identity and optional routing hints.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CvmServerRef {
    /// Lowercase hex Nostr public key.
    pub pubkey: String,
    /// Relay hints. Only approved canonical origins reach the transport.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
}

/// Public discovery data. Unknown prices and capabilities are omitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CvmServer {
    /// Public key and operational relays.
    #[serde(flatten)]
    pub server: CvmServerRef,
    /// Display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Human-readable description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// MCP capabilities such as `tools` and `resources`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    /// Pricing inferred only from verified capability prices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_required: Option<bool>,
}

/// Server discovery filters. An empty kind list matches nothing.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CvmDiscoverQuery {
    /// Optional free-text filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// Restrict announcements to these supported kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<u64>>,
    /// Relay origins to search.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
    /// Maximum results from all sources combined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Maximum time accepted for one operation, including the admission queue.
pub const MAX_CVM_TIMEOUT_MS: u64 = 300_000;
/// Default duration of one CVM operation and server request.
pub const DEFAULT_CVM_TIMEOUT_MS: u64 = 30_000;
/// Default active slots per authenticated endpoint.
pub const DEFAULT_CVM_MAX_IN_FLIGHT: usize = 8;
/// Default waiting slots per authenticated endpoint.
pub const DEFAULT_CVM_MAX_QUEUED: usize = 32;

/// Per-endpoint admission policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CvmConcurrencyOptions {
    /// At least one active operation is required.
    pub max_in_flight: usize,
    /// Waiting slots. Zero turns off queuing.
    pub max_queued: usize,
}

impl Default for CvmConcurrencyOptions {
    fn default() -> Self {
        Self {
            max_in_flight: DEFAULT_CVM_MAX_IN_FLIGHT,
            max_queued: DEFAULT_CVM_MAX_QUEUED,
        }
    }
}

/// A napplet's constraint on payment, never authority to spend.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CvmPayment {
    /// Do not spend or consume a previous paid authorization.
    Deny,
    /// Require explicit user consent.
    #[default]
    Prompt,
    /// Require a standing, scoped allowance.
    Allow,
}

impl CvmPayment {
    pub(super) fn unsupported(self) -> CvmTransportError {
        match self {
            Self::Prompt => CvmTransportError::PaymentRequired,
            Self::Deny | Self::Allow => CvmTransportError::PaymentDenied,
        }
    }
}

/// Execution options passed to a provider. Payment support is opt-in at the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CvmRequestOptions {
    /// Time left in the original deadline, in milliseconds.
    pub timeout_ms: u64,
    /// Initialize MCP before the operation if necessary.
    pub initialize: bool,
    /// Invocation payment policy.
    pub payment: CvmPayment,
}

impl Default for CvmRequestOptions {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_CVM_TIMEOUT_MS,
            initialize: false,
            payment: CvmPayment::Prompt,
        }
    }
}

/// One tool in a host-configured registry family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CvmToolPin {
    /// Exact tool name.
    pub name: String,
    /// CEP-15 digest of the name and normalized schemas.
    pub schema_hash: String,
}

/// Operator-selected registry membership. One server must implement every pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CvmRegistryFamily {
    /// Local display label.
    pub family: String,
    /// Trusted provider candidate.
    pub server: CvmServerRef,
    /// Required tool identities.
    pub tools: Vec<CvmToolPin>,
    /// Optional user-facing description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// CEP-15 category hints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
}

/// Live tool description after schema verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CvmRegistryTool {
    /// Verified name and hash.
    #[serde(flatten)]
    pub pin: CvmToolPin,
    /// Optional description from the live inventory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Complete input schema, retaining annotations.
    pub input_schema: Value,
    /// Complete output schema, when advertised.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

/// Verified registry selection. A hash lookup returns a singleton tool set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CvmRegistryEntry {
    /// Local family label.
    pub family: String,
    /// Description of this family.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Distinct tool hashes.
    pub schema_hashes: Vec<String>,
    /// Provider with a verified, complete live inventory.
    pub selected: CvmServerRef,
    /// Candidates implementing this exact selection.
    pub providers: Vec<CvmServerRef>,
    /// The verified tools.
    pub tools: Vec<CvmRegistryTool>,
}
