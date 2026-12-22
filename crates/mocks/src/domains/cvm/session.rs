use super::validation::{BAD_MCP, McpForm, Policy, Result, id_key};
use crate::{
    MockService,
    domains::increment,
    handler::Engine,
    store::{items, text},
};
use serde_json::{Value, json};

fn key(window: &str, server: &str) -> String {
    format!("{window}:{server}")
}

pub(super) fn open<'a>(state: &'a mut Value, window: &str, server: &str) -> &'a mut Value {
    let session = &mut state["sessions"][key(window, server)];
    if session.is_null() {
        *session = json!({
            "windowId":window,"pubkey":server,"usedRequestIds":[],
            "outstandingServerRequests":[],"initialized":false
        });
    }
    session
}

pub(super) fn close(state: &mut Value, window: &str, server: &str) {
    let name = key(window, server);
    state["sessions"]
        .as_object_mut()
        .expect("CVM sessions")
        .remove(&name);
    if let Some(deadlines) = state["_cvm"].as_object_mut() {
        deadlines.remove(&name);
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    let servers = state["sessions"]
        .as_object()
        .expect("CVM sessions")
        .values()
        .filter(|s| s["windowId"] == window)
        .map(|s| text(&s["pubkey"]).to_owned())
        .collect::<Vec<_>>();
    for server in servers {
        close(state, window, &server);
    }
}

fn accept_response(state: &mut Value, window: &str, server: &str, mcp: &Value) -> Result<()> {
    // An unmatched response cannot create participation in a server session.
    let name = key(window, server);
    let id = id_key(&mcp["id"]).expect("validated MCP correlation ID");
    let Some(session) = state["sessions"].get_mut(&name) else {
        return Err(BAD_MCP);
    };
    let outstanding = session["outstandingServerRequests"]
        .as_array_mut()
        .expect("server request IDs");
    let index = outstanding.iter().position(|k| k == &id).ok_or(BAD_MCP)?;
    outstanding.remove(index);
    state["_cvm"][name]
        .as_object_mut()
        .expect("server request timers")
        .remove(&id);
    Ok(())
}

pub(super) fn accept(
    state: &mut Value,
    window: &str,
    server: &str,
    form: McpForm,
    mcp: &Value,
) -> Result<()> {
    match form {
        McpForm::Response => accept_response(state, window, server, mcp),
        McpForm::Notification => {
            if mcp["method"] == "notifications/cancelled" {
                let target = id_key(&mcp["params"]["requestId"]).ok_or(BAD_MCP)?;
                let used = &state["sessions"][key(window, server)]["usedRequestIds"];
                if !items(used).iter().any(|id| id == &target) {
                    return Err(BAD_MCP);
                }
            }
            open(state, window, server);
            Ok(())
        }
        McpForm::Request => {
            let session = open(state, window, server);
            let id = id_key(&mcp["id"]).expect("validated MCP correlation ID");
            let used = session["usedRequestIds"]
                .as_array_mut()
                .expect("client request IDs");
            if used.iter().any(|k| k == &id) {
                return Err(BAD_MCP);
            }
            used.push(json!(id));
            if mcp["method"] == "initialize" {
                session["initialized"] = json!(true);
            }
            Ok(())
        }
    }
}

pub(super) fn expire(engine: &mut Engine) {
    let state = &mut engine.data;
    let Some(deadlines) = state["_cvm"].as_object_mut() else {
        return;
    };
    let mut expired = Vec::new();
    for (name, timers) in deadlines {
        timers
            .as_object_mut()
            .expect("server request timers")
            .retain(|id, due| {
                let active = due
                    .as_u64()
                    .is_some_and(|deadline| deadline > engine.now_ms);
                if !active {
                    expired.push((name.clone(), id.clone()));
                }
                active
            });
    }
    for (name, id) in expired {
        state["sessions"][name]["outstandingServerRequests"]
            .as_array_mut()
            .expect("server request IDs")
            .retain(|pending| pending != &id);
    }
}

pub(super) fn event(server: &str, message: Value) -> Value {
    json!({"type":"cvm.event","server":{"pubkey":server},"message":message})
}

fn outbound(method: &str, params: Option<Value>) -> Option<Value> {
    if method.is_empty()
        || method == "notifications/payment_required"
        || params.as_ref().is_some_and(|v| !v.is_object())
    {
        return None;
    }
    let mut message = json!({"jsonrpc":"2.0","method":method});
    if let Some(fields) = params {
        message["params"] = fields;
    }
    Some(message)
}

impl MockService {
    /// Deliver a server notification to an open CVM session. Returns false
    /// when the session is closed or recipient policy rejects delivery.
    pub fn emit_notification(
        &self,
        window: &str,
        server: &str,
        method: &str,
        params: Option<Value>,
    ) -> bool {
        if self.domain() != "cvm" || !crate::is_hex(server, 64) {
            return false;
        }
        let Some(mcp) = outbound(method, params) else {
            return false;
        };
        let engine = self.mock.lock();
        engine.data["sessions"].get(key(window, server)).is_some()
            && engine.mailbox.push(window, event(server, mcp))
    }

    /// Issue a server request to one participating endpoint. Advance the mock
    /// clock to expire unanswered requests after `serverRequestTimeoutMs`.
    pub fn emit_server_request(
        &self,
        window: &str,
        server: &str,
        method: &str,
        params: Option<Value>,
    ) -> Option<String> {
        if self.domain() != "cvm" || !crate::is_hex(server, 64) {
            return None;
        }
        let mut mcp = outbound(method, params)?;
        let mut engine = self.mock.lock();
        let name = key(window, server);
        engine.data["sessions"].get(&name)?;
        let timeout = Policy::from(&engine.options)
            .expect("session validated immutable options")
            .server_timeout;
        let due = engine.now_ms.saturating_add(timeout);
        let id = format!("srv-{}", increment(&mut engine.data["serverRequests"]));
        mcp["id"] = json!(id);
        if !engine.mailbox.push(window, event(server, mcp)) {
            return None;
        }
        let pending = format!("string:{id}");
        engine.data["sessions"][&name]["outstandingServerRequests"]
            .as_array_mut()
            .expect("server request IDs")
            .push(json!(pending));
        engine.data["_cvm"][name][pending] = json!(due);
        Some(id)
    }
}
