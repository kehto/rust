//! Branch transactions and explicit remote effects.

use super::{Reply, commit_id, error, invalid, is_oid, object_store, require_room};
use crate::{domains::increment, store::text};
use serde_json::{Value, json};

fn valid_ref(name: &str, tags: bool) -> bool {
    (name.starts_with("refs/heads/") || tags && name.starts_with("refs/tags/"))
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(['~', '^', ':', '?', '*', '[', '\\'])
        && !name.bytes().any(|byte| byte <= b' ' || byte == 127)
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn branch(request: &Value) -> Result<&str, Value> {
    let name = text(&request["ref"]);
    valid_ref(name, false)
        .then_some(name)
        .ok_or_else(|| invalid("ref must be refs/heads/…"))
}

fn remote<'a>(state: &Value, request: &'a Value) -> Result<&'a str, Value> {
    let remote = text(&request["remote"]);
    state["remotes"]
        .get(remote)
        .map(|_| remote)
        .ok_or_else(|| json!({"code":"not-found","message":"unknown remote"}))
}

pub(super) fn update_ref(state: &mut Value, request: &Value) -> Reply {
    let name = branch(request)?;
    let expected = &request["expected"];
    let target = &request["oid"];
    if expected.is_null() && target.is_null() {
        return Err(invalid("expected and oid cannot both be null"));
    }
    if !expected.is_null() && !is_oid(text(expected)) {
        return Err(invalid("invalid expected"));
    }
    if !target.is_null() {
        commit_id(state, target)?;
    }
    let refs = &mut state["refs"];
    if &refs[name] != expected {
        return Err(error("conflict"));
    }
    if target.is_null() {
        refs.as_object_mut()
            .expect("Git reference map")
            .remove(name);
    } else {
        if expected.is_null() {
            require_room(refs)?;
        }
        refs[name] = target.clone();
    }
    Ok(request.clone())
}

pub(super) fn fetch(state: &Value, m: &Value) -> Reply {
    let id = remote(state, m)?;
    let name = text(&m["ref"]);
    if !valid_ref(name, true) {
        return Err(invalid("invalid ref"));
    }
    let oid = state["remotes"][id]["refs"]
        .get(name)
        .ok_or_else(|| error("not-found"))?;
    Ok(json!({"ref":name,"oid":oid}))
}

pub(super) fn push(state: &mut Value, request: &Value) -> Reply {
    let id = remote(state, request)?;
    let name = branch(request)?;
    let oid = commit_id(state, &request["oid"])?;
    if let Some(current) = state["remotes"][id]["refs"][name].as_str() {
        if !object_store(state).is_ancestor(current, oid) {
            return Err(json!({"code":"conflict","message":"non-fast-forward"}));
        }
    } else {
        require_room(&state["remotes"][id]["refs"])?;
    }
    state["remotes"][id]["refs"][name] = oid.into();
    Ok(json!({"outcome":"complete","receipts":[
        {"effect":"objects","destination":format!("{id}:objects"),"status":"accepted","oid":oid},
        {"effect":"ref","destination":format!("{id}:refs"),"status":"accepted","oid":oid,"ref":name}
    ]}))
}

pub(super) fn propose(state: &mut Value, request: &Value) -> Reply {
    let id = remote(state, request)?;
    if !valid_ref(text(&request["target"]), false) {
        return Err(invalid("target must be refs/heads/…"));
    }
    if text(&request["title"]).is_empty() || !request["description"].is_string() {
        return Err(invalid("title and description required"));
    }
    let base = commit_id(state, &request["base"])?;
    let head = commit_id(state, &request["head"])?;
    if base == head || !object_store(state).is_ancestor(base, head) {
        return Err(json!({"code":"conflict","message":"base must be a proper ancestor of head"}));
    }
    require_room(&state["remotes"][id]["proposals"])?;
    let number = increment(&mut state["counters"]["proposal"]);
    let locator = format!("https://forge.example.org/distro-notes/proposals/{number}");
    state["remotes"][id]["proposals"]
        .as_array_mut()
        .expect("proposal history")
        .push(json!({
            "target":request["target"],"base":base,"head":head,
            "title":request["title"],"description":request["description"],"locator":locator
        }));
    Ok(json!({"outcome":"complete","receipts":[
        {"effect":"proposal","destination":format!("{id}:proposals"),"status":"accepted","oid":head,"locator":locator}
    ]}))
}
