//! ContextVM test servers following napplet/naps PR 31 at 28cf1bdb5c64.
//! The servers are local, free fixtures. They have no transport keys,
//! payment backend or live registry. Their CEP-15 selectors are deterministic
//! placeholders shared with the web tests.

mod fixtures;
mod registry;
mod session;
mod validation;

pub use fixtures::*;
pub use validation::{McpForm, classify_mcp_message, is_cvm_server_ref, validate_cvm_options};

use crate::{MockOptions, MockRouteContext, MockService, handler::Engine, result_type};
use serde_json::{Value, json};
use validation::{BAD_MCP, DEFAULT_TIMEOUT, INVALID, Policy, Result, server_key, unsigned};

/// Validate host overrides at construction, including the 1–300000 ms
/// range of the mock's `serverRequestTimeoutMs`. The shared mock factory
/// also accepts these overrides and reports invalid configuration on use.
///
/// ```
/// use kehto_mocks::{MockOptions,try_create_mock_cvm_service};
/// use serde_json::json;
/// let options = MockOptions::default().with_override("cvm",json!({"maxTimeoutMs":60000}));
/// let service = try_create_mock_cvm_service(options).unwrap();
/// let result = service.dispatch("one",&json!({"type":"cvm.discover","id":"servers"}));
/// assert_eq!(result[0]["servers"][0]["name"],"EchoVM");
/// ```
pub fn try_create_mock_cvm_service(options: MockOptions) -> Result<MockService> {
    Policy::from(&options)?;
    Ok(super::create_mock_cvm_service(options))
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if let Err(error) = route(c, state) {
        c.fail(error);
    }
}

fn route(c: &mut MockRouteContext<'_>, state: &mut Value) -> Result<()> {
    let policy = Policy::from(c.options).map_err(|_| INVALID)?;
    match c.route {
        "cvm.discover" => respond(c, None, registry::discover(c.message)?, None),
        "cvm.request" => request(c, state, &policy)?,
        "cvm.close" => close(c, state, server_key(&c.message["server"])?),
        "cvm.registry.list" => respond(c, None, registry::list(c.message)?, None),
        "cvm.registry.describe" => respond(c, None, registry::describe(c.message)?, None),
        "cvm.registry.has" => respond(c, None, registry::has(c.message, &policy)?, None),
        "cvm.registry.call" => {
            let (server, fields) = registry::call(c.message, &policy)?;
            session::open(state, c.window_id, server);
            respond(c, Some(server), fields, None);
        }
        // The shared router admits only the seven NAP-CVM request types.
        _ => {}
    }
    Ok(())
}

fn request(c: &mut MockRouteContext<'_>, state: &mut Value, policy: &Policy<'_>) -> Result<()> {
    let server = server_key(&c.message["server"])?;
    let mcp = &c.message["message"];
    let form = classify_mcp_message(mcp).ok_or(BAD_MCP)?;
    validate_cvm_options(c.message.get("options"), policy.max_timeout)?;
    if policy.denied(server)
        || mcp["method"] == "notifications/payment_required"
        || mcp["error"]["code"] == -32042
    {
        return Err("policy denied");
    }
    let fixture = find_mock_cvm_server(server).ok_or("server not found")?;
    session::accept(state, c.window_id, server, form, mcp)?;
    if form != McpForm::Request {
        respond(c, Some(server), json!({}), None);
        return Ok(());
    }
    let progress = mcp["params"]["_meta"].get("progressToken").map(|token| {
        session::event(
            server,
            json!({
                "jsonrpc":"2.0","method":"notifications/progress",
                "params":{"progressToken":token,"progress":100,"total":100}
            }),
        )
    });
    respond(
        c,
        Some(server),
        json!({"message":fixtures::dispatch(fixture,mcp)}),
        progress,
    );
    Ok(())
}

fn respond(
    c: &mut MockRouteContext<'_>,
    server: Option<&str>,
    mut fields: Value,
    progress: Option<Value>,
) {
    let latency = c.latency_ms();
    if latency == 0 {
        if let Some(message) = progress {
            c.push(message);
        }
        c.reply(fields);
        return;
    }
    let timeout = server
        .and_then(|_| unsigned(&c.message["options"]["timeoutMs"]))
        .unwrap_or(DEFAULT_TIMEOUT);
    // Keep correlation private to queued envelopes. A close can cancel both
    // pending progress and the final reply for one server on one endpoint.
    if latency >= timeout {
        fields = json!({"error":"relay timeout"});
    } else if let Some(mut message) = progress {
        message["_cvm"] = json!(server);
        c.defer(latency, message, false);
    }
    fields["type"] = json!(result_type(c.route));
    if let Some(id) = c.message["id"].as_str() {
        fields["id"] = json!(id);
    }
    if let Some(key) = server {
        fields["_cvm"] = json!(key);
    }
    c.defer(latency.min(timeout), fields, false);
}

fn close(c: &mut MockRouteContext<'_>, state: &mut Value, server: &str) {
    let mut cancelled = Vec::new();
    c.cancel_matching(|message| {
        if message["_cvm"] != server {
            return false;
        }
        if message["type"] != "cvm.event" {
            cancelled
                .push(json!({"type":message["type"],"id":message["id"],"error":"session closed"}));
        }
        true
    });
    session::close(state, c.window_id, server);
    for failure in cancelled {
        c.defer(c.latency_ms().min(DEFAULT_TIMEOUT), failure, false);
    }
    respond(c, None, json!({}), None);
}

pub(crate) fn on_due(_: &mut Value, message: &mut Value, _: &str) -> bool {
    message
        .as_object_mut()
        .expect("queued CVM envelope")
        .remove("_cvm");
    true
}

pub(crate) fn advance_clock(_: &str, engine: &mut Engine, _: u64) {
    session::expire(engine);
}

pub(crate) fn destroy(_: &str, state: &mut Value, window: &str) {
    session::destroy(state, window);
}
