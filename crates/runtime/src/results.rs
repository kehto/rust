//! Denials use each NAP's own result shape. Unknown types receive no reply.

use serde_json::{Value, json};

pub(crate) fn field<'a>(msg: &'a Value, name: &str) -> &'a str {
    msg[name].as_str().unwrap_or_default()
}

fn result(message: &Value, mut fields: Value) -> Value {
    fields["type"] = Value::String(format!("{}.result", field(message, "type")));
    fields["id"] = Value::String(field(message, "id").into());
    fields
}

pub(crate) fn canonical(message: &Value) -> Option<Value> {
    let fields = match field(message, "type") {
        "theme.get" => {
            json!({"theme":{"colors":{"background":"#0a0a0a","text":"#e0e0e0","primary":"#7aa2f7"}}})
        }
        "identity.getPublicKey" => json!({"pubkey":""}),
        "identity.getRelays" => json!({"relays":{}}),
        "identity.getProfile" => json!({"profile":null}),
        "identity.getFollows" | "identity.getMutes" | "identity.getBlocked" => {
            json!({"pubkeys":[]})
        }
        "identity.getList" => json!({"entries":[]}),
        "identity.getZaps" => json!({"zaps":[]}),
        "identity.getBadges" => json!({"badges":[]}),
        _ => return None,
    };
    Some(result(message, fields))
}

fn intent(message: &Value, denied: bool) -> Value {
    let mut fields = match field(message, "type") {
        "intent.invoke" => {
            let request = &message["request"];
            let action = field(request, "action");
            json!({"result":{"ok":false,"archetype":field(request,"archetype"),"action":if action.is_empty(){"open"}else{action},"handled":false,"error":if denied{"invoke rejected"} else {"no handler"}}})
        }
        "intent.available" => {
            json!({"availability":{"archetype":field(message,"archetype"),"available":false,"candidates":[],"hasDefault":false}})
        }
        _ => json!({"handlers":[]}),
    };
    if denied && message["type"] != "intent.invoke" {
        fields["error"] = json!("intent request denied");
    }
    result(message, fields)
}

pub(crate) fn denial(message: &Value, reason: &str) -> Option<Value> {
    let kind = field(message, "type");
    if let Some(reply) = canonical(message) {
        return Some(reply);
    }
    let id = field(message, "id");
    let (domain, action) = kind.split_once('.')?;
    let fields = match (domain, action) {
        ("intent", _) => return Some(intent(message, true)),
        ("relay" | "outbox", "subscribe") => {
            return Some(
                json!({"type":format!("{domain}.closed"),"subId":message["subId"].as_str()?,"reason":reason}),
            );
        }
        ("relay" | "outbox", "publish" | "publishEncrypted") => json!({"ok":false,"error":reason}),
        ("outbox", "query") => json!({"events":[],"error":reason}),
        ("outbox", "resolveRelays") => {
            json!({"plan":{"relays":[],"source":"policy"},"error":reason})
        }
        ("upload", "info") => json!({"info":{"rails":[]},"error":reason}),
        ("keys", "registerAction") => {
            json!({"actionId":field(&message["action"],"id"),"error":reason})
        }
        ("notify", "permission.request") => {
            return Some(json!({"type":"notify.permission.result","id":id,"granted":false}));
        }
        ("count", "query") | ("lists", "add" | "remove") => {
            json!({"ok":false,"error":"policy-denied","reason":reason})
        }
        ("lists", "supported") | ("fs", _) => json!({"error":"policy-denied"}),
        ("common", "getProfile") => {
            let target = field(message, "target");
            let valid = target.len() == 64
                && target
                    .bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'));
            json!({"ok":false,"pubkey":if valid{target}else{""},"error":reason})
        }
        ("common", "follows") => json!({"ok":false,"pubkeys":[],"error":reason}),
        ("config", "registerSchema") | ("common", _) => json!({"ok":false,"error":reason}),
        ("gamepad", "subscribe") => {
            return Some(
                json!({"type":"gamepad.state","available":false,"reason":"blocked","focused":false,"pads":[]}),
            );
        }
        ("link", "open") => json!({"status":"denied","error":reason}),
        ("cvm", _) => json!({"error":"policy denied"}),
        ("resource", "info" | "bytes" | "bytesMany") => {
            // NAP-RESOURCE #80 defines a fixed machine code. A diagnostic
            // belongs in message. There is no response to resource.cancel.
            return Some(
                json!({"type":format!("{kind}.error"),"id":id,"error":"blocked-by-policy","message":reason}),
            );
        }
        ("inc", "subscribe" | "channel.open")
        | ("notify", "send")
        | ("media", "session.create")
        | ("relay", "query")
        | ("outbox", "getEvent")
        | ("storage" | "upload" | "dm" | "serial" | "ble" | "webrtc", _) => json!({"error":reason}),
        _ => return None,
    };
    Some(result(message, fields))
}

pub(crate) fn fallback(message: &Value) -> Option<Value> {
    if let Some(reply) = canonical(message) {
        return Some(reply);
    }
    let kind = field(message, "type");
    let fields = match kind {
        "intent.invoke" | "intent.available" | "intent.handlers" => {
            return Some(intent(message, false));
        }
        "keys.registerAction" => json!({"actionId":field(&message["action"],"id")}),
        // A runtime with no notification backend cannot claim a delivery or
        // grant. NAP-NOTIFY #11 still requires the correlated result.
        "notify.permission.request" | "notify.send" => {
            return denial(message, "notification service unavailable");
        }
        "media.session.create" => match field(message, "owner") {
            "napplet" => json!({"owner":"napplet","error":"media service unavailable"}),
            "shell" => json!({"owner":"shell","error":"unsupported owner mode"}),
            _ => json!({"error":"missing owner"}),
        },
        _ => return None,
    };
    Some(result(message, fields))
}

/// A service can disappear after a document has received its interfaces.
/// Complete requests on those already exposed wires using each domain's
/// failure shape. Cleanup and one-way messages still receive no response.
pub(crate) fn unavailable(message: &Value) -> Option<Value> {
    let fields = match field(message, "type") {
        "config.get" | "config.subscribe" => {
            return Some(json!({
                "type":"config.schemaError","code":"no-schema","error":"No active configuration schema"
            }));
        }
        // NAP-CONFIG defines schema errors only. Without a provider this
        // host supports no draft and must not acknowledge registration.
        "config.registerSchema" => {
            json!({"ok":false,"code":"unsupported-draft","error":"No supported schema draft"})
        }
        "cvm.registry.has" => json!({"has":false}),
        kind if kind.starts_with("cvm.") => json!({"error":"unsupported method"}),
        kind if kind.starts_with("fs.") => json!({"error":"unsupported"}),
        "gamepad.subscribe" => {
            return Some(json!({
                "type":"gamepad.state","available":false,"reason":"unavailable","focused":false,"pads":[]
            }));
        }
        "lists.supported" => json!({"lists":[]}),
        "lists.add" | "lists.remove" => {
            json!({"ok":false,"error":"unsupported-list","reason":"No list provider","supported":[]})
        }
        "link.open" => return denial(message, "blocked-by-policy"),
        kind if kind.starts_with("dm.") => return denial(message, "unavailable"),
        kind if kind.starts_with("outbox.") => return denial(message, "relay list unavailable"),
        kind if kind.starts_with("upload.") => return denial(message, "no server configured"),
        kind if kind.starts_with("resource.") => {
            return denial(message, "resource service unavailable");
        }
        _ => return denial(message, "unsupported"),
    };
    Some(result(message, fields))
}
