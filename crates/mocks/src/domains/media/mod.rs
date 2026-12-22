//! NAP-MEDIA #10 (7806f438) plus the optional torrent selector from #133
//! (8ea49c337cf3). Each caller sees the same independently authorized synthetic
//! fixtures. There are no real readers, network requests or ambient jobs.
mod playback;

use super::increment;
use crate::{
    FIXTURES, MockRouteContext, MockService,
    handler::{Engine, Mailbox, Pending},
    is_hex,
    store::{items, text},
};
pub(super) use playback::advance_clock;
use serde_json::{Value, json};

pub(super) fn configure(state: &mut Value, options: &Value) {
    for (id, job) in state["torrentJobs"]
        .as_object_mut()
        .expect("torrent fixture map")
    {
        merge(job, &options["torrentJobs"][id]);
    }
}

fn merge(record: &mut Value, patch: &Value) {
    if let Some(fields) = patch.as_object() {
        for (key, value) in fields {
            record[key] = value.clone();
        }
    }
}

fn playlist() -> &'static [Value] {
    items(&FIXTURES["MOCK_MEDIA_PLAYLIST"])
}

fn metadata(item: &Value) -> Value {
    json!({"title":item["title"],"artist":item["artist"],"album":item["album"],
        "artwork":{"url":item["artwork"]},"duration":item["duration"]})
}

fn actions(list: &Value) -> Vec<Value> {
    let mut result = vec![];
    for action in items(list) {
        if items(&FIXTURES["MEDIA_SHELL_CONTROLS"]).contains(action) && !result.contains(action) {
            result.push(action.clone());
        }
    }
    result
}

fn canonical(state: &mut Value, window: &str, hint: Option<&Value>) -> Option<String> {
    let mut id = String::new();
    if let Some(hint) = hint {
        let hint = hint.as_str()?;
        if hint.is_empty()
            || hint.len() > 64
            || !hint
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        {
            return None;
        }
        id = hint.into();
    }
    while id.is_empty()
        || state["usedIds"]
            .as_object()
            .expect("session id map")
            .values()
            .any(|list| items(list).iter().any(|v| v == &id))
    {
        id = format!("media-{}", increment(&mut state["counter"]));
    }
    if state["usedIds"][window].is_null() {
        state["usedIds"][window] = json!([]);
    }
    state["usedIds"][window]
        .as_array_mut()
        .expect("session id set")
        .push(json!(id));
    Some(id)
}

fn torrent(state: &Value, selector: &Value, session: &mut Value) -> Result<(), &'static str> {
    let (Some(job_id), Some(index)) = (selector["jobId"].as_str(), selector["fileIndex"].as_u64())
    else {
        return Err("invalid source");
    };
    let Some(job) = state["torrentJobs"].get(job_id) else {
        return Err("source not found");
    };
    if index != 0 {
        return Err("invalid source");
    }
    if job["ready"] != true {
        return Err("source not ready");
    }
    if job["selected"] != true {
        return Err("source blocked");
    }
    session["state"]["duration"] = job["duration"].clone();
    session["torrentJobId"] = json!(job_id);
    Ok(())
}

fn source(state: &Value, src: &Value, session: &mut Value) -> Result<(), &'static str> {
    let live = session["live"] == true;
    session["source"] = src.clone();
    session["state"] = json!({"status":"paused","position":0,"volume":1});
    session["actions"] = if live {
        json!(["play", "pause", "stop", "volume"])
    } else {
        json!(["play", "pause", "stop", "seek", "volume"])
    };
    if let Some(selector) = src.get("torrent") {
        if live
            || ["url", "blossomHash", "nostr"]
                .iter()
                .any(|key| src.get(*key).is_some())
        {
            return Err("invalid source");
        }
        return torrent(state, selector, session);
    }
    if src.get("nostr").is_some() {
        return Err("unsupported source");
    }
    if let Some(hash) = src.get("blossomHash") {
        return is_hex(text(hash), 64)
            .then_some(())
            .ok_or("unsupported source");
    }
    let Some(raw) = src.get("url") else {
        return Err("missing source");
    };
    if !text(raw).starts_with("https://") || url::Url::parse(text(raw)).is_err() {
        return Err("source blocked");
    }
    if let Some((index, item)) = playlist()
        .iter()
        .enumerate()
        .find(|(_, item)| item["url"] == *raw)
    {
        let mut info = metadata(item);
        info["mediaType"] = json!("audio");
        merge(&mut info, &session["metadata"]);
        session["metadata"] = info;
        session["playlistIndex"] = json!(index);
        session["state"]["duration"] = item["duration"].clone();
        session["actions"]
            .as_array_mut()
            .expect("action list")
            .extend([json!("next"), json!("prev")]);
    }
    Ok(())
}

fn create(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let m = c.message;
    let owner = text(&m["owner"]);
    if !matches!(owner, "shell" | "napplet") {
        return c.fail("missing owner");
    }
    let options = c.options.overrides.get("media").unwrap_or(&Value::Null);
    let count = state["sessions"]
        .as_object()
        .expect("session map")
        .values()
        .filter(|s| s["windowId"] == c.window_id)
        .count();
    if count as u64 >= options["maxSessionsPerWindow"].as_u64().unwrap_or(16) {
        return c.reply(json!({"error":"session limit exceeded","owner":owner}));
    }
    let Some(id) = canonical(state, c.window_id, m.get("sessionId")) else {
        return c.reply(json!({"error":"invalid session ID","owner":owner}));
    };
    let mut session = json!({
        "sessionId": id,
        "windowId": c.window_id,
        "owner": owner,
        "metadata": {},
        "actions": actions(&m["capabilities"]),
        "live": m["live"] == true,
        "state": {"status": "stopped"}
    });
    merge(&mut session["metadata"], &m["metadata"]);
    if m["context"].is_object() {
        session["context"] = m["context"].clone();
    }
    let autoplay = m["autoplay"] == true;
    if owner == "shell" {
        if let Err(error) = source(state, &m["source"], &mut session) {
            return c.reply(json!({"error":error,"owner":owner}));
        }
        if autoplay && options["autoplayPolicy"] == "deny" {
            return c.reply(json!({"error":"autoplay denied","owner":owner}));
        }
    }
    c.reply(json!({"sessionId":id,"owner":owner}));
    c.push(
        json!({"type":"media.controls","sessionId":id,"controls":FIXTURES["MEDIA_SHELL_CONTROLS"]}),
    );
    if owner == "shell" {
        c.push(json!({"type":"media.capabilities","sessionId":id,"actions":session["actions"]}));
        if autoplay {
            c.push(json!({"type":"media.state","sessionId":id,"status":"buffering"}));
            session["state"]["status"] = json!("playing");
        }
        c.push(playback::snapshot(&session));
    }
    state["sessions"][&id] = session;
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route == "media.session.create" {
        create(c, state);
    } else {
        let id = text(&c.message["sessionId"]);
        if state["sessions"][id]["windowId"] != c.window_id {
            return;
        }
        let session = &mut state["sessions"][id];
        let napplet = session["owner"] == "napplet";
        match c.route {
            "media.session.update" => merge(&mut session["metadata"], &c.message["metadata"]),
            "media.session.destroy" => retire(state, c.mailbox, c.pending, id, "destroyed"),
            "media.state" if napplet => playback::report(session, c.message),
            "media.capabilities" if napplet => {
                session["actions"] = json!(actions(&c.message["actions"]))
            }
            "media.command" if !napplet => {
                playback::command(session, c.message, &mut |m| c.push(m))
            }
            _ => {}
        }
    }
    playback::schedule(state, c.options, c.now_ms.saturating_add(c.latency_ms()));
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["sessions"]
        .as_object_mut()
        .expect("session map")
        .retain(|_, s| s["windowId"] != window);
    state["usedIds"]
        .as_object_mut()
        .expect("session id map")
        .remove(window);
    playback::unschedule(state);
}

pub(super) fn revoke(e: &mut Engine, window: &str) {
    retire_matching(e, |s| s["windowId"] == window, "policy");
}

fn retire_matching(e: &mut Engine, predicate: impl Fn(&Value) -> bool, reason: &str) {
    let ids = e.data["sessions"]
        .as_object()
        .expect("session map")
        .iter()
        .filter(|(_, s)| predicate(s))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        retire(&mut e.data, &e.mailbox, &mut e.pending, &id, reason);
    }
}

fn retire(
    state: &mut Value,
    mailbox: &Mailbox,
    pending: &mut Vec<Pending>,
    id: &str,
    reason: &str,
) {
    let Some(session) = state["sessions"]
        .as_object_mut()
        .expect("session map")
        .remove(id)
    else {
        return;
    };
    let window = text(&session["windowId"]);
    // Even when a test retires during simulated latency, creation must precede
    // the terminal event. No buffered state may follow that event.
    pending.retain(|p| {
        if p.message["sessionId"] != id {
            return true;
        }
        if p.message["type"] == "media.session.create.result" {
            p.deliver_reply();
        }
        false
    });
    mailbox.push(
        window,
        json!({"type":"media.session.ended","sessionId":id,"reason":reason}),
    );
    playback::unschedule(state);
}

impl MockService {
    /// Retire an active media session exactly once. Defaults to preemption.
    pub fn retire(&self, session_id: &str, reason: Option<&str>) {
        if self.domain() != "media" {
            return;
        }
        let mut engine = self.mock.lock();
        let e = &mut *engine;
        retire(
            &mut e.data,
            &e.mailbox,
            &mut e.pending,
            session_id,
            reason.unwrap_or("preempted"),
        );
    }
    /// Remove a synthetic torrent source and retire all of its bound sessions.
    pub fn remove_torrent_job(&self, job_id: &str) {
        if self.domain() != "media" {
            return;
        }
        let mut e = self.mock.lock();
        e.data["torrentJobs"]
            .as_object_mut()
            .expect("torrent fixture map")
            .remove(job_id);
        retire_matching(
            &mut e,
            |s| s["torrentJobId"] == job_id,
            "source-unavailable",
        );
    }
}
