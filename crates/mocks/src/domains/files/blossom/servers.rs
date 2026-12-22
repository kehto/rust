//! BUD-03 server preferences use ordered kind-10063 fixture events.

use crate::{
    MOCK_EPOCH_SECONDS, MockRouteContext, build_mock_event,
    domains::increment,
    mock_pubkey,
    store::{items, strings, text},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use url::Url;

pub(super) fn origin(server: &str) -> Option<String> {
    let (scheme, _) = server.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let url = Url::parse(server).ok()?;
    (url.username().is_empty() && url.password().is_none())
        .then(|| url.origin().ascii_serialization())
}

pub(super) fn user(opts: &Value) -> String {
    opts["userPubkey"]
        .as_str()
        .map_or_else(|| mock_pubkey("alice"), str::to_owned)
}

pub(super) fn initial(state: &mut Value, opts: &Value) {
    if opts.get("servers").is_none() && opts.get("userPubkey").is_none() {
        return;
    }
    let pubkey = user(opts);
    if let Some(servers) = opts["servers"].as_array() {
        state["serverList"] = Value::Array(servers.clone());
    }
    let origins: Vec<_> = strings(&state["serverList"]).filter_map(origin).collect();
    for blob in state["blobs"]
        .as_object_mut()
        .expect("blob table")
        .values_mut()
    {
        blob["uploader"] = json!(pubkey);
        blob["servers"] = json!(origins);
    }
    state["serial"] = json!(0);
    if items(&state["serverList"]).is_empty() {
        state
            .as_object_mut()
            .expect("blossom state")
            .remove("serverListEvent");
    } else {
        publish(state, &pubkey, MOCK_EPOCH_SECONDS);
    }
}

fn publish(state: &mut Value, pubkey: &str, at: u64) {
    let serial = increment(&mut state["serial"]);
    let tags: Vec<_> = strings(&state["serverList"])
        .map(|url| json!(["server", url]))
        .collect();
    state["serverListEvent"] = build_mock_event(
        &format!("blossom:servers:{pubkey}:{serial}"),
        &json!({"kind":10063,"pubkey":pubkey,"tags":tags,"created_at":at}),
    );
}

fn result(state: &Value) -> Value {
    let mut fields = json!({"ok":true,"servers":state["serverList"]});
    if let Some(event) = state.get("serverListEvent") {
        fields["eventId"] = event["id"].clone();
        fields["result"] = json!({"event":event});
    }
    fields
}

fn update(c: &MockRouteContext<'_>, servers: &mut Vec<Value>) -> Result<bool, &'static str> {
    match c.route {
        "blossom.addServer" => {
            let request = &c.message["request"];
            let server = text(&request["server"]);
            origin(server).ok_or("invalid-server")?;
            servers.retain(|v| v != server);
            let pos = request["position"]
                .as_u64()
                .unwrap_or(u64::MAX)
                .min(servers.len() as u64) as usize;
            servers.insert(pos, json!(server));
        }
        "blossom.removeServer" => {
            let server = c.message["server"].as_str().ok_or("invalid-server")?;
            let Some(index) = servers.iter().position(|v| v == server) else {
                return Ok(false);
            };
            if servers.len() == 1 {
                return Err("empty-server-list");
            }
            servers.remove(index);
        }
        _ => {
            let wanted = c.message["servers"]
                .as_array()
                .filter(|v| v.iter().all(Value::is_string))
                .ok_or("invalid-request")?;
            if wanted.is_empty() {
                return Err("empty-server-list");
            }
            let distinct: BTreeSet<_> = wanted.iter().map(text).collect();
            if wanted.len() != servers.len()
                || distinct.len() != wanted.len()
                || servers.iter().any(|v| !distinct.contains(text(v)))
            {
                return Err("invalid-server-list");
            }
            servers.clone_from(wanted);
        }
    }
    Ok(true)
}

pub(super) fn handle(c: &MockRouteContext<'_>, state: &mut Value, opts: &Value) -> Value {
    if c.route == "blossom.servers" {
        return result(state);
    }
    let outcome = if opts["signedIn"] == false {
        Err("not-signed-in")
    } else {
        update(c, state["serverList"].as_array_mut().expect("server list"))
    };
    match outcome {
        Ok(true) => publish(state, &user(opts), c.now_ms / 1000),
        Ok(false) => {}
        Err(error) => return json!({"ok":false,"servers":state["serverList"],"error":error}),
    }
    result(state)
}
