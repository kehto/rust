use super::{
    CvmDiscoverQuery, CvmRequestOptions, CvmResult, CvmServerRef, CvmTransportError::*,
    MAX_CVM_TIMEOUT_MS,
};
use serde_json::Value;
use url::Url;

/// The three JSON-RPC forms on the CVM wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpMessageForm {
    /// Requires a matching response.
    Request,
    /// Completes on publication.
    Notification,
    /// Answers a server request and completes on publication.
    Response,
}

/// Classify a single MCP message. Reject batches and invalid field combinations.
///
/// ```
/// use kehto_services::{mcp_message_form, McpMessageForm};
/// let request = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
/// assert_eq!(mcp_message_form(&request), Some(McpMessageForm::Request));
/// ```
pub fn mcp_message_form(value: &Value) -> Option<McpMessageForm> {
    let msg = value.as_object()?;
    if msg.get("jsonrpc")? != "2.0" || msg.get("params").is_some_and(|p| !p.is_object()) {
        return None;
    }
    let id = msg.get("id");
    if id.is_some_and(|v| !valid_id(v)) {
        return None;
    }
    match (msg.get("method"), msg.get("result"), msg.get("error")) {
        (Some(Value::String(name)), None, None) if !name.is_empty() => Some(if id.is_some() {
            McpMessageForm::Request
        } else {
            McpMessageForm::Notification
        }),
        (None, result, error) if id.is_some() && !msg.contains_key("params") => {
            let valid = match (result, error) {
                (Some(Value::Object(_)), None) => true,
                (None, Some(err)) => integer(&err["code"]) && err["message"].is_string(),
                _ => false,
            };
            valid.then_some(McpMessageForm::Response)
        }
        _ => None,
    }
}

fn integer(value: &Value) -> bool {
    value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|n| n.fract() == 0.)
}

pub(super) fn valid_id(value: &Value) -> bool {
    value.is_string() || integer(value)
}

pub(super) fn id_key(value: &Value) -> String {
    if let Some(number) = value.as_f64().filter(|_| value.is_f64()) {
        return format!("{:.0}", number + 0.0);
    }
    value.to_string()
}

pub(super) fn hex_key(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn canonical_relays(relays: &[String]) -> CvmResult<Vec<String>> {
    let mut origins = Vec::new();
    if relays.len() > 32 {
        return Err(InvalidRequest);
    }
    for raw in relays {
        let url = Url::parse(raw).map_err(|_| InvalidRequest)?;
        if raw.len() > 2048
            || !matches!(url.scheme(), "ws" | "wss")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(InvalidRequest);
        }
        let origin = url.origin().ascii_serialization();
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    Ok(origins)
}

pub(super) fn server_ref(value: &Value) -> CvmResult<CvmServerRef> {
    let server: CvmServerRef = serde_json::from_value(value.clone()).map_err(|_| InvalidRequest)?;
    if !value.is_object() || !hex_key(&server.pubkey) || server.relays.len() > 32 {
        return Err(InvalidRequest);
    }
    Ok(server)
}

pub(super) fn discovery(value: Option<&Value>) -> CvmResult<CvmDiscoverQuery> {
    let Some(value) = value else {
        return Ok(CvmDiscoverQuery::default());
    };
    if !value.is_object()
        || ["search", "kinds", "limit"]
            .iter()
            .any(|k| value.get(k).is_some_and(Value::is_null))
    {
        return Err(InvalidRequest);
    }
    let query: CvmDiscoverQuery =
        serde_json::from_value(value.clone()).map_err(|_| InvalidRequest)?;
    if query.limit.is_some_and(|n| !(1..=100).contains(&n))
        || query
            .search
            .as_ref()
            .is_some_and(|s| s.encode_utf16().count() > 256)
        || query.relays.len() > 32
    {
        return Err(InvalidRequest);
    }
    Ok(query)
}

pub(super) fn options(value: Option<&Value>, max: u64) -> CvmResult<CvmRequestOptions> {
    let mut options = CvmRequestOptions::default();
    if let Some(value) = value {
        if !value.is_object() {
            return Err(InvalidRequest);
        }
        if value.get("timeoutMs").is_some_and(|v| {
            !v.as_u64()
                .is_some_and(|n| (1..=MAX_CVM_TIMEOUT_MS).contains(&n))
        }) {
            return Err(InvalidTimeout);
        }
        options = serde_json::from_value(value.clone()).map_err(|_| InvalidRequest)?;
    }
    if options.timeout_ms > max {
        return Err(TimeoutOutOfPolicy);
    }
    Ok(options)
}
