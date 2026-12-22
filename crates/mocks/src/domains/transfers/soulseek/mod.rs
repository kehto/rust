//! NAP-SOULSEEK #135 892ed8d4909c. Searches and transfers are polled,
//! with each handle scoped to one endpoint and a separate grant for reads.
mod transfer;

use super::{config, fields, next, uint};
use crate::{
    MockRouteContext, MockService,
    handler::Engine,
    linux_distros, search_linux_distros,
    store::{items, text},
};
use serde_json::{Value, json};

const QUERIES: usize = 4;
const TRANSFERS: usize = 8;
const PAGE: u64 = 100;
const READ: u64 = 65536;
const TEXT: usize = 1024;
const TIMEOUT: u64 = 30000;

type Outcome = Result<Value, Value>;

fn error(code: &str, message: &str) -> Value {
    json!({"code":code,"message":message})
}
fn invalid(message: &str) -> Value {
    error("invalid_request", message)
}
fn unavailable() -> Value {
    error("unavailable", "No online Soulseek account")
}

fn max_results(options: &Value) -> u64 {
    options["maxResults"].as_u64().unwrap_or(500).max(1)
}

fn info(state: &Value, options: &Value) -> Value {
    json!({"state":state["accountState"],"canSave":options["canSave"]!=false,
    "maxQueries":QUERIES,"maxTransfers":TRANSFERS,"maxResults":max_results(options),
    "maxPageSize":PAGE,"maxReadBytes":READ,"maxTextBytes":TEXT,
    "queryTimeoutMs":TIMEOUT,"pollIntervalMs":1000})
}

fn valid_text(value: &Value) -> bool {
    let s = text(value);
    !s.is_empty() && s.len() <= TEXT && !s.contains('\0')
}

fn validate(c: &MockRouteContext<'_>) -> Result<(), Value> {
    let allowed: &[&str] = match c.route {
        "soulseek.info" | "soulseek.transfers" => &[],
        "soulseek.search" => &["request"],
        "soulseek.browse" => &["username"],
        "soulseek.results" => &["queryId", "after", "limit"],
        "soulseek.stop" => &["queryId"],
        "soulseek.download" => &["fileId"],
        "soulseek.read" => &["transferId", "offset", "length"],
        "soulseek.release" => &["handle", "kind"],
        _ => &["transferId"],
    };
    if c.message
        .as_object()
        .expect("routed message")
        .keys()
        .any(|key| !matches!(key.as_str(), "type" | "id") && !allowed.contains(&key.as_str()))
    {
        return Err(invalid("unknown request field"));
    }
    if allowed.iter().any(|key| {
        matches!(*key, "queryId" | "fileId" | "transferId" | "handle")
            && !valid_text(&c.message[*key])
    }) {
        return Err(invalid("Handle must be nonempty text"));
    }
    Ok(())
}

fn public_query(query: &Value) -> Value {
    fields(
        query,
        &[
            "queryId",
            "kind",
            "state",
            "count",
            "maxResults",
            "maxPageSize",
            "timeoutMs",
            "reason",
            "error",
        ],
    )
}

fn window_entries<'a>(map: &'a Value, window: &'a str) -> impl Iterator<Item = &'a Value> {
    map.as_object()
        .expect("window handles")
        .values()
        .filter(move |entry| entry["windowId"] == window)
}

fn search(request: &Value) -> Result<Vec<&'static Value>, Value> {
    let term = text(&request["text"]);
    if !valid_text(&request["text"]) || term.trim().is_empty() {
        return Err(invalid("request.text must be a nonempty string"));
    }
    if request.get("username").is_some_and(|v| !valid_text(v)) {
        return Err(invalid("request.username must be a nonempty string"));
    }
    if request
        .as_object()
        .expect("search fields")
        .keys()
        .any(|key| !matches!(key.as_str(), "text" | "username"))
    {
        return Err(invalid("unknown request field"));
    }
    let mut images = search_linux_distros(term);
    if let Some(name) = request.get("username") {
        images.retain(|image| image["sharedBy"] == *name);
    }
    Ok(images)
}

fn admit(c: &MockRouteContext<'_>, state: &mut Value, options: &Value) -> Outcome {
    let browse = c.route == "soulseek.browse";
    let images = if browse {
        let user = &c.message["username"];
        if !valid_text(user) {
            return Err(invalid("username must be a nonempty string"));
        }
        linux_distros()
            .iter()
            .filter(|image| image["sharedBy"] == *user)
            .collect()
    } else {
        search(&c.message["request"])?
    };
    if state["accountState"] != "online" {
        return Err(unavailable());
    }
    if window_entries(&state["queries"], c.window_id).count() >= QUERIES {
        return Err(error("limit_exceeded", "Query limit reached"));
    }
    let kind = if browse { "browse" } else { "search" };
    let id = format!("{}{}", &kind[..1], next(&mut state["nextQuery"]));
    let mut pending = Vec::new();
    for image in images {
        let file_id = format!("f{}", next(&mut state["nextFile"]));
        let path = format!(
            "Linux\\{}\\{}",
            text(&image["distro"]),
            text(&image["fileName"])
        );
        let file = json!({"fileId":file_id,"username":image["sharedBy"],"path":path,
            "size":image["sizeBytes"].to_string(),"locked":false,"extension":"iso"});
        state["handles"][file_id] =
            json!({"windowId":c.window_id,"queryId":id,"image":image,"file":file});
        pending.push(file);
    }
    let mut query = json!({"queryId":id,"kind":kind,"state":"collecting","count":0,
        "maxResults":max_results(options),"maxPageSize":PAGE,"timeoutMs":TIMEOUT,
        "windowId":c.window_id,"files":[],"pending":pending});
    if browse {
        query["username"] = c.message["username"].clone();
    }
    let result = public_query(&query);
    state["queries"][id] = query;
    Ok(result)
}

fn query(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let id = text(&c.message["queryId"]);
    let query = state["queries"]
        .as_object_mut()
        .expect("queries")
        .get_mut(id)
        .filter(|query| query["windowId"] == c.window_id)
        .ok_or_else(|| error("not_found", "Query handle is unavailable"))?;
    if c.route == "soulseek.stop" {
        if query["state"] == "collecting" {
            query["state"] = json!("stopped");
            query["reason"] = json!("cancelled");
            query["pending"] = json!([]);
        }
        return Ok(public_query(query));
    }
    let after = c
        .message
        .get("after")
        .map_or(Some(0), Value::as_u64)
        .filter(|n| *n <= uint(&query["count"]))
        .ok_or_else(|| invalid("after is out of range"))?;
    let limit = c
        .message
        .get("limit")
        .map_or(Some(PAGE), Value::as_u64)
        .filter(|n| *n > 0 && *n <= PAGE)
        .ok_or_else(|| invalid("limit must be 1..maxPageSize"))?;
    let next = (after + limit).min(uint(&query["count"]));
    let files = &items(&query["files"])[after as usize..next as usize];
    Ok(json!({"query":public_query(query),"files":files,"next":next}))
}

fn release(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let key = match text(&c.message["kind"]) {
        "query" => "queries",
        "transfer" => "transfers",
        _ => return Err(invalid("kind must be query or transfer with a text handle")),
    };
    let id = text(&c.message["handle"]);
    let released = state[key][id]["windowId"] == c.window_id;
    if released {
        state[key]
            .as_object_mut()
            .expect("active handles")
            .remove(id);
        if key == "queries" {
            state["handles"]
                .as_object_mut()
                .expect("file handles")
                .retain(|_, entry| entry["queryId"] != id);
        }
    }
    Ok(json!({"released":released}))
}

fn route(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    validate(c)?;
    let opts = config(c.options, "soulseek");
    match c.route {
        "soulseek.info" => Ok(info(state, opts)),
        "soulseek.search" | "soulseek.browse" => admit(c, state, opts),
        "soulseek.results" | "soulseek.stop" => query(c, state),
        "soulseek.release" => release(c, state),
        _ => transfer::route(c, state, opts),
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    // Unlike a file ID, a wire ID cannot be retried during the same
    // endpoint lifetime, even after release. Drop duplicate envelopes.
    let id = &c.message["id"];
    if !valid_text(id) {
        return;
    }
    let seen = &mut state["requests"][c.window_id];
    if seen.get(text(id)).is_some() {
        return;
    }
    seen[text(id)] = json!(true);
    match route(c, state) {
        Ok(value) => c.reply(json!({"value":value})),
        Err(error) => c.reply(json!({"error":error})),
    }
}

pub(super) fn destroy(state: &mut Value, window: &str, closed: bool) {
    for key in ["transfers", "queries", "handles"] {
        state[key]
            .as_object_mut()
            .expect("owned handles")
            .retain(|_, entry| entry["windowId"] != window);
    }
    if closed && let Some(requests) = state["requests"].as_object_mut() {
        requests.remove(window);
    }
}

pub(super) fn active(state: &Value) -> bool {
    state["queries"]
        .as_object()
        .expect("queries")
        .values()
        .any(|q| q["state"] == "collecting")
        || state["transfers"]
            .as_object()
            .expect("transfers")
            .values()
            .any(|t| matches!(text(&t["state"]), "queued" | "transferring"))
}

fn step(query: &mut Value, batch: usize) {
    if query["state"] != "collecting" {
        return;
    }
    let browse = query["kind"] == "browse";
    if browse
        && !linux_distros()
            .iter()
            .any(|image| image["sharedBy"] == query["username"])
    {
        query["state"] = json!("failed");
        query["error"] = error("peer_unavailable", "Peer cannot be reached");
        return;
    }
    let capacity = uint(&query["maxResults"]) - uint(&query["count"]);
    let pending = query["pending"].as_array_mut().expect("pending files");
    let count = batch.min(pending.len()).min(capacity as usize);
    let received = pending.drain(..count).collect::<Vec<_>>();
    let done = pending.is_empty();
    let files = query["files"].as_array_mut().expect("received files");
    files.extend(received);
    query["count"] = json!(files.len());
    if count as u64 == capacity {
        query["pending"] = json!([]);
        query["state"] = json!("complete");
        query["reason"] = json!("limit");
    } else if done {
        query["state"] = json!("complete");
        query["reason"] = json!(if browse { "peer_complete" } else { "deadline" });
    }
}

pub(super) fn advance(engine: &mut Engine, steps: u32) {
    let batch = config(&engine.options, "soulseek")["batchSize"]
        .as_u64()
        .unwrap_or(3)
        .max(1);
    let state = &mut engine.data;
    for _ in 0..steps {
        if !active(state) {
            break;
        }
        for query in state["queries"]
            .as_object_mut()
            .expect("queries")
            .values_mut()
        {
            step(query, batch as usize);
        }
        for transfer in state["transfers"]
            .as_object_mut()
            .expect("transfers")
            .values_mut()
        {
            transfer::step(transfer);
        }
    }
}

pub(super) fn revoke_pending(engine: &mut Engine, affected: impl Fn(&str, &Value) -> bool) {
    super::revoke_replies(engine, |target, message| {
        affected(target, message)
            .then(|| json!({"error":error("revoked","Soulseek authorization was revoked")}))
    });
}

impl MockService {
    /// Toggle permission to read completed Soulseek transfers.
    pub fn set_read_authorization(&self, allowed: bool) {
        if self.domain() == "soulseek" {
            let mut engine = self.mock.lock();
            engine.data["readsAuthorized"] = json!(allowed);
            if !allowed {
                revoke_pending(&mut engine, |_, message| {
                    message["type"] == "soulseek.read.result" && message.get("value").is_some()
                });
            }
        }
    }

    /// Simulate an online, offline, or unconfigured Soulseek account.
    /// A temporary outage preserves handles. Removing the account invalidates them.
    pub fn set_account_state(&self, state: &str) -> bool {
        if self.domain() != "soulseek" || !matches!(state, "online" | "offline" | "unconfigured") {
            return false;
        }
        let mut engine = self.mock.lock();
        if state == "unconfigured" {
            revoke_pending(&mut engine, |_, _| true);
            for key in ["queries", "transfers", "handles"] {
                engine.data[key] = json!({});
            }
        }
        engine.data["accountState"] = json!(state);
        true
    }
}
