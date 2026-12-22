use crate::{MockOptions, is_hex, store::strings};
use serde::Serialize;
use serde_json::Value;

pub(super) const INVALID: &str = "invalid request";
pub(super) const BAD_MCP: &str = "invalid message";
pub(super) const MAX_TIMEOUT: u64 = 300_000;
pub(super) const DEFAULT_TIMEOUT: u64 = 30_000;

pub(super) type Result<T> = std::result::Result<T, &'static str>;

/// NAP-CVM preserves the direction and correlation rules of each MCP form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum McpForm {
    /// Method with a caller ID. The result carries an MCP reply.
    Request,
    /// Method without an ID. Only the envelope receives an acknowledgment.
    Notification,
    /// A reply to a previously delivered server request.
    Response,
}

fn integer(value: &Value) -> bool {
    value.as_f64().is_some_and(|number| number.fract() == 0.)
}

pub(super) fn unsigned(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|n| n.fract() == 0. && *n >= 0.)
            .map(|n| n as u64)
    })
}

pub(super) fn id_key(id: &Value) -> Option<String> {
    if let Some(s) = id.as_str() {
        return Some(format!("string:{s}"));
    }
    if !integer(id) {
        return None;
    }
    if id.is_f64() {
        // JSON-RPC treats 1.0 and 1 as the same integer. Keep large JSON
        // integers exact when the parser retained a native 64-bit value.
        let number = id.as_f64().unwrap_or_default();
        let normalized = if number == 0. { 0. } else { number };
        return Some(format!("number:{normalized}"));
    }
    Some(format!("number:{id}"))
}

/// Classify a JSON-RPC message, rejecting batches, invalid IDs, malformed
/// error objects and combinations that have no unambiguous direction.
///
/// ```
/// use kehto_mocks::{classify_mcp_message, McpForm};
/// let ping = serde_json::json!({"jsonrpc":"2.0","method":"ping","id":1});
/// assert_eq!(classify_mcp_message(&ping),Some(McpForm::Request));
/// ```
pub fn classify_mcp_message(message: &Value) -> Option<McpForm> {
    let m = message.as_object()?;
    if message["jsonrpc"] != "2.0" || m.get("params").is_some_and(|p| !p.is_object()) {
        return None;
    }
    let has_id = m.contains_key("id");
    if has_id && id_key(&message["id"]).is_none() {
        return None;
    }
    match (m.get("method"), m.get("result"), m.get("error")) {
        (Some(Value::String(method)), None, None) if !method.is_empty() => Some(if has_id {
            McpForm::Request
        } else {
            McpForm::Notification
        }),
        (None, Some(Value::Object(_)), None) if has_id && !m.contains_key("params") => {
            Some(McpForm::Response)
        }
        // The draft requires integer code and text message. Web accepts any
        // object here, including an empty one.
        (None, None, Some(error))
            if has_id
                && !m.contains_key("params")
                && integer(&error["code"])
                && error["message"].is_string() =>
        {
            Some(McpForm::Response)
        }
        _ => None,
    }
}

pub(super) fn text_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.iter().all(Value::is_string))
}

/// Check the lowercase hexadecimal server key and optional relay-hint list.
pub fn is_cvm_server_ref(value: &Value) -> bool {
    value["pubkey"].as_str().is_some_and(|key| is_hex(key, 64))
        && value.get("relays").is_none_or(text_array)
}

pub(super) fn server_key(server: &Value) -> Result<&str> {
    if !is_cvm_server_ref(server) {
        return Err(INVALID);
    }
    Ok(crate::store::text(&server["pubkey"]))
}

/// Validate the request or registry-call options against protocol bounds
/// and a host timeout ceiling. `None` means the options field was omitted.
pub fn validate_cvm_options(value: Option<&Value>, max_timeout_ms: u64) -> Result<()> {
    let Some(value) = value else { return Ok(()) };
    if !value.is_object()
        || value.get("initialize").is_some_and(|v| !v.is_boolean())
        || value
            .get("payment")
            .is_some_and(|v| !matches!(v.as_str(), Some("deny" | "prompt" | "allow")))
        || value
            .get("cache")
            .is_some_and(|v| !matches!(v.as_str(), Some("default" | "reload" | "no-store")))
        || value.get("server").is_some_and(|v| !is_cvm_server_ref(v))
    {
        return Err(INVALID);
    }
    if let Some(timeout) = value.get("timeoutMs") {
        let ms = unsigned(timeout)
            .filter(|n| (1..=MAX_TIMEOUT).contains(n))
            .ok_or("invalid timeout")?;
        if ms > max_timeout_ms {
            return Err("timeout out of policy");
        }
    }
    Ok(())
}

pub(super) struct Policy<'a> {
    pub max_timeout: u64,
    pub server_timeout: u64,
    denied: Option<&'a Value>,
}

impl<'a> Policy<'a> {
    pub fn from(options: &'a MockOptions) -> Result<Self> {
        let config = options.overrides.get("cvm");
        let field = |name: &str| config.and_then(|c| c.get(name));
        let server_timeout = match field("serverRequestTimeoutMs") {
            Some(value) => unsigned(value)
                .filter(|n| (1..=MAX_TIMEOUT).contains(n))
                .ok_or("serverRequestTimeoutMs must be an integer from 1 through 300000")?,
            None => DEFAULT_TIMEOUT,
        };
        let denied = field("deniedServers");
        if !denied.is_none_or(text_array) {
            return Err("deniedServers must be a list of keys");
        }
        let max_timeout = match field("maxTimeoutMs") {
            Some(value) => unsigned(value).ok_or("maxTimeoutMs must be a nonnegative integer")?,
            None => MAX_TIMEOUT,
        };
        Ok(Self {
            max_timeout,
            server_timeout,
            denied,
        })
    }

    pub fn denied(&self, key: &str) -> bool {
        self.denied
            .is_some_and(|list| strings(list).any(|s| s == key))
    }
}
