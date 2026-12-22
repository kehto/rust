use super::{Engine, MockService, items, merge, metadata, playlist, text};
use crate::MockOptions;
use serde_json::{Value, json};

pub(super) fn snapshot(session: &Value) -> Value {
    let mut message = session["state"].clone();
    message["type"] = json!("media.state");
    message["sessionId"] = session["sessionId"].clone();
    message
}

fn valid_number(v: &Value, is_volume: bool) -> bool {
    v.as_f64()
        .is_some_and(|n| n >= 0.0 && (!is_volume || n <= 1.0))
}

pub(super) fn report(session: &mut Value, message: &Value) {
    if !matches!(
        text(&message["status"]),
        "playing" | "paused" | "stopped" | "buffering"
    ) {
        return;
    }
    let mut next = json!({"status":message["status"]});
    for field in ["position", "duration", "volume"] {
        if valid_number(&message[field], field == "volume") {
            next[field] = message[field].clone();
        }
    }
    if message["reason"].is_string() {
        next["reason"] = message["reason"].clone();
    }
    session["state"] = next;
}

fn valid(session: &Value, message: &Value) -> bool {
    let action = &message["action"];
    items(&session["actions"]).contains(action)
        && (!matches!(text(action), "seek" | "volume")
            || valid_number(&message["value"], action == "volume"))
}

fn clear_reason(session: &mut Value) {
    session["state"]
        .as_object_mut()
        .expect("playback state")
        .remove("reason");
}

pub(super) fn command(session: &mut Value, message: &Value, emit: &mut dyn FnMut(Value)) {
    if !valid(session, message) {
        return;
    }
    let action = text(&message["action"]);
    let mut buffer =
        json!({"type":"media.state","sessionId":session["sessionId"],"status":"buffering"});
    let torrent = session["torrentJobId"].is_string();
    match action {
        "play" => {
            if session["state"]["status"] != "playing" {
                if torrent {
                    emit(buffer);
                }
                session["state"]["status"] = json!("playing");
                session["state"]["reason"] = json!("user");
            }
        }
        "pause" | "stop" => {
            let stopped = action == "stop";
            session["state"]["status"] = json!(if stopped { "stopped" } else { "paused" });
            if stopped {
                session["state"]["position"] = json!(0);
            }
            session["state"]["reason"] = json!("user");
        }
        "seek" => {
            let duration = &session["state"]["duration"];
            let position = if duration.is_number() && duration.as_f64() < message["value"].as_f64()
            {
                duration
            } else {
                &message["value"]
            }
            .clone();
            session["state"]["position"] = position.clone();
            clear_reason(session);
            if torrent {
                buffer["position"] = position;
                emit(buffer);
            }
        }
        "volume" => {
            session["state"]["volume"] = message["value"].clone();
            clear_reason(session);
        }
        _ => {
            let tracks = playlist();
            let index = session["playlistIndex"]
                .as_u64()
                .expect("playlist actions only on tracks") as usize;
            let index = (index
                + if action == "next" {
                    1
                } else {
                    tracks.len() - 1
                })
                % tracks.len();
            let item = &tracks[index];
            session["playlistIndex"] = json!(index);
            merge(&mut session["metadata"], &metadata(item));
            session["state"]["duration"] = item["duration"].clone();
            session["state"]["position"] = json!(0);
            session["state"]["reason"] = json!("user");
        }
    }
    emit(snapshot(session));
}

fn playing(session: &Value) -> bool {
    session["owner"] == "shell" && session["state"]["status"] == "playing"
}

fn interval(options: &MockOptions) -> Option<u64> {
    options.overrides.get("media")?["tickMs"]
        .as_u64()
        .filter(|ms| *ms > 0)
}

pub(super) fn schedule(state: &mut Value, options: &MockOptions, now: u64) {
    if let Some(at) = interval(options).and_then(|ms| now.checked_add(ms))
        && state.get("_tickAt").is_none()
        && state["sessions"]
            .as_object()
            .expect("session map")
            .values()
            .any(playing)
    {
        state["_tickAt"] = json!(at);
    }
}

pub(super) fn unschedule(state: &mut Value) {
    if !state["sessions"]
        .as_object()
        .expect("session map")
        .values()
        .any(playing)
    {
        state
            .as_object_mut()
            .expect("media state")
            .remove("_tickAt");
    }
}

fn tick(e: &mut Engine, ms: u64) {
    for session in e.data["sessions"]
        .as_object_mut()
        .expect("session map")
        .values_mut()
    {
        if !playing(session) {
            continue;
        }
        clear_reason(session);
        let state = &mut session["state"];
        let position = state["position"].as_f64().unwrap_or_default() + ms as f64 / 1000.;
        if state["duration"].as_f64().is_some_and(|d| position >= d) {
            state["position"] = state["duration"].clone();
            state["status"] = json!("stopped");
            state["reason"] = json!("ended");
        } else {
            state["position"] = if position.fract() == 0.0 {
                json!(position as u64)
            } else {
                json!(position)
            };
        }
        e.mailbox
            .push(text(&session["windowId"]), snapshot(session));
    }
    unschedule(&mut e.data);
}

pub(crate) fn advance_clock(e: &mut Engine) {
    let Some(interval) = interval(&e.options) else {
        return;
    };
    while let Some(at) = e.data["_tickAt"].as_u64().filter(|at| *at <= e.now_ms) {
        e.data
            .as_object_mut()
            .expect("media state")
            .remove("_tickAt");
        tick(e, interval);
        schedule(&mut e.data, &e.options, at);
    }
}

impl MockService {
    /// Advance playback by a duration in milliseconds, including natural ends.
    pub fn tick(&self, ms: u64) {
        if self.domain() == "media" {
            tick(&mut self.mock.lock(), ms);
        }
    }
    /// Simulate a permitted player command from a host control.
    pub fn command(&self, session_id: &str, command_fields: &Value) {
        if self.domain() != "media" {
            return;
        }
        let mut engine = self.mock.lock();
        let e = &mut *engine;
        let Some(session) = e.data["sessions"].get_mut(session_id) else {
            return;
        };
        if !valid(session, command_fields) {
            return;
        }
        let window = text(&session["windowId"]).to_owned();
        if session["owner"] == "napplet" {
            let mut message = json!({"type":"media.command","sessionId":session_id,"action":command_fields["action"]});
            for key in ["value", "reason"] {
                if let Some(field) = command_fields.get(key) {
                    message[key] = field.clone();
                }
            }
            e.mailbox.push(&window, message);
        } else {
            command(session, command_fields, &mut |message| {
                e.mailbox.push(&window, message);
            });
            schedule(&mut e.data, &e.options, e.now_ms);
        }
    }
}
