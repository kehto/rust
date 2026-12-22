use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use thiserror::Error;

/// HTTP dialect of a host-selected model.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmProviderProtocol {
    /// Chat Completions and compatible providers.
    OpenaiChat,
    /// Responses, including the optional signed-in profile.
    OpenaiResponses,
    /// Anthropic Messages.
    AnthropicMessages,
    /// Gemini generateContent and streamGenerateContent.
    Gemini,
}

/// Header that carries a host-owned credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmCredentialHeader {
    /// HTTP Authorization with a Bearer prefix.
    AuthorizationBearer,
    /// Azure-style API key.
    ApiKey,
    /// Anthropic API key.
    XApiKey,
    /// Google API key.
    XGoogApiKey,
}

/// Optional Responses route profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmResponsesProfile {
    /// Stream-only endpoint with namespaced tools and restricted sampling options.
    ChatgptSignIn,
}

/// Requested level of detail for a provider's public summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LlmReasoningSummary {
    /// Let the backend choose.
    Auto,
    /// Ask for a short summary.
    Concise,
    /// Ask for a detailed summary.
    Detailed,
}

/// Tool grouping required by the signed-in Responses route.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct LlmToolNamespace {
    /// Name used both in tool declarations and in prior calls.
    pub name: String,
    /// Description of the entire group.
    pub description: String,
}

/// Options specific to the Responses dialect.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmResponsesOptions {
    /// Omit for standard Responses endpoints.
    pub profile: Option<LlmResponsesProfile>,
    /// Request a display-only reasoning summary when supported.
    pub reasoning_summary: Option<LlmReasoningSummary>,
    /// Override the default group on the signed-in route.
    pub tool_namespace: Option<LlmToolNamespace>,
}

/// Provider configuration held by the host. A credential or extra header may
/// contain secrets, so endpoints deliberately have no Debug or Serialize impl.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmProviderEndpoint {
    /// Provider dialect.
    pub protocol: LlmProviderProtocol,
    /// Trusted base URL, including any API version prefix.
    pub base_url: String,
    /// Model name selected by the host.
    pub model: String,
    /// Optional secret, sent only in the credential header.
    pub credential: Option<String>,
    /// Override the protocol-specific header.
    pub credential_header: Option<LlmCredentialHeader>,
    /// Host-defined HTTP headers.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Upper bound on requested output tokens.
    pub max_output_tokens: Option<u64>,
    /// Reject replay of tool history when the model needs opaque provider state.
    pub requires_opaque_reasoning: Option<bool>,
    /// Additional Responses options.
    #[serde(default)]
    pub responses: LlmResponsesOptions,
}

impl LlmProviderEndpoint {
    /// Configure an endpoint without credentials or optional settings.
    pub fn new(
        protocol: LlmProviderProtocol,
        base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            protocol,
            base_url: base_url.into(),
            model: model.into(),
            credential: None,
            credential_header: None,
            headers: BTreeMap::new(),
            max_output_tokens: None,
            requires_opaque_reasoning: None,
            responses: LlmResponsesOptions::default(),
        }
    }

    pub(super) fn always_streams(&self) -> bool {
        self.protocol == LlmProviderProtocol::OpenaiResponses
            && self.responses.profile == Some(LlmResponsesProfile::ChatgptSignIn)
    }
}

/// Options for a single HTTP request.
#[derive(Clone, Copy, Debug, Default)]
pub struct LlmProviderRequestOptions {
    /// Request an event stream.
    pub stream: bool,
}

/// Fully encoded request for a trusted host HTTP adapter. Keep headers private.
pub struct LlmHttpRequest {
    /// Provider URL, excluding credentials supplied via the endpoint.
    pub url: String,
    /// HTTP verb, always POST.
    pub method: &'static str,
    /// Headers may contain a bearer token or API key.
    pub headers: BTreeMap<String, String>,
    /// UTF-8 JSON.
    pub body: String,
}

/// One part of a conversation, including assistant tool calls and public summaries.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LlmPart {
    /// Plain text.
    Text {
        /// Text content.
        text: String,
    },
    /// A display-only summary. Request conversion removes it from history.
    Thinking {
        /// Public summary text.
        text: String,
    },
    /// An inline image.
    Image {
        /// MIME type, such as image/png.
        mime_type: String,
        /// Base64 without a data URL prefix.
        data: String,
    },
    /// A model's request to call a tool. Execution remains a host decision.
    ToolCall {
        /// Correlation ID used by a following tool result.
        tool_call_id: String,
        /// Tool name.
        name: String,
        /// Parsed arguments. The host still needs to validate them against its schema.
        arguments: Map<String, Value>,
    },
}

/// Origin of a message in a local conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LlmRole {
    /// Host instruction.
    System,
    /// User prompt.
    User,
    /// Previous model output.
    Assistant,
    /// Result of a host-supplied tool.
    ToolResult,
}

/// One turn, or the result of a previous tool call.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmMessage {
    /// Speaker.
    pub role: LlmRole,
    /// Ordered parts of this message.
    pub content: Vec<LlmPart>,
    /// Original call ID for a tool result.
    pub tool_call_id: Option<String>,
    /// Original tool name for a tool result.
    pub tool_name: Option<String>,
    /// Tool result reports a failure.
    #[serde(default)]
    pub is_error: bool,
}

impl LlmMessage {
    /// Build a text-only turn.
    pub fn text(role: LlmRole, text: impl Into<String>) -> Self {
        Self {
            role,
            content: vec![LlmPart::Text { text: text.into() }],
            tool_call_id: None,
            tool_name: None,
            is_error: false,
        }
    }
}

/// Count inline images across all turns, including images returned by tools.
pub fn count_llm_images(messages: &[LlmMessage]) -> usize {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .filter(|part| matches!(part, LlmPart::Image { .. }))
        .count()
}

/// Check whether the complete text from a JSON turn parses as an object.
/// Validate the object's shape against your application schema separately.
pub fn is_json_object_text(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|value| value.is_object())
}

/// Declaration offered to a model.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize)]
pub struct LlmTool {
    /// Public tool name.
    pub name: String,
    /// Description sent to the model.
    pub description: Option<String>,
    /// Input JSON Schema. Omission means an object with no properties.
    pub parameters: Option<Map<String, Value>>,
}

/// Tool-choice policy without a specific tool name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LlmToolChoiceMode {
    /// Let the provider choose.
    Auto,
    /// Do not call tools on this turn.
    None,
    /// Require at least one tool call.
    Required,
}

/// A named tool or a general selection policy.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum LlmToolChoice {
    /// General policy.
    Mode(LlmToolChoiceMode),
    /// Require a specific name.
    Named {
        /// Name of the selected tool.
        name: String,
    },
}

/// Output format requested from a provider.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LlmFormat {
    /// Natural language.
    #[default]
    Text,
    /// A JSON object.
    Json,
}

/// A provider-independent generation request. Endpoint and credentials are
/// passed separately by the host.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LlmGenerationRequest {
    /// Conversation in chronological order.
    pub messages: Vec<LlmMessage>,
    /// Requested output format.
    pub format: LlmFormat,
    /// Sampling temperature within the provider's bounds.
    pub temperature: Option<f64>,
    /// Optional output limit, capped by the endpoint's limit.
    pub max_tokens: Option<u64>,
    /// Available tools for this call.
    pub tools: Vec<LlmTool>,
    /// How the model may choose tools.
    pub tool_choice: Option<LlmToolChoice>,
}

/// Reason the model stopped producing output.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LlmFinish {
    /// Normal completion.
    Stop,
    /// Output token budget exhausted.
    Length,
    /// A complete tool call is ready for validation.
    ToolUse,
    /// Provider refused the request.
    Refusal,
}

/// Token counts reported by the model. Optional counters remain absent when unknown.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsage {
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Tokens reused from a cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Tokens written to the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// Reasoning tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

/// Normalized response from one model turn.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct LlmGeneration {
    /// Ordered text, thinking and complete tool-call parts.
    pub content: Vec<LlmPart>,
    /// Normalized terminal marker.
    pub finish: LlmFinish,
    /// Optional usage totals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<LlmUsage>,
}

/// Provider failure containing no echoed content or credentials.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum LlmServiceError {
    /// The chosen dialect cannot represent this request.
    #[error("{0}")]
    Unsupported(&'static str),
    /// Malformed data or a transport failure.
    #[error("{0}")]
    ProviderError(&'static str),
    /// Non-success status, excluding the provider's response body.
    #[error("The provider responded with HTTP {0}.")]
    Http(u16),
    /// The host cancelled the operation.
    #[error("The operation was aborted.")]
    Cancelled,
}

impl LlmServiceError {
    /// Stable error code shared with the web provider helpers.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsupported(_) => "unsupported",
            Self::ProviderError(_) | Self::Http(_) => "provider-error",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Result of a host-side model operation.
pub type LlmResult<T> = Result<T, LlmServiceError>;
