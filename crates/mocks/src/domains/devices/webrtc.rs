use super::{Mailbox, MockRouteContext, MockService, Value, items, json, options, text};
use crate::FIXTURES;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const INVALID: &str = "invalid request";

/// Decoded length of RFC 4648 standard base64 with canonical padding and zero pad bits.
///
/// ```
/// use kehto_mocks::mock_canonical_base64_length;
/// assert_eq!(mock_canonical_base64_length("AAEC/w=="), Some(4));
/// assert_eq!(mock_canonical_base64_length("AAEC/x=="), None);
/// ```
pub fn mock_canonical_base64_length(bytes: &str) -> Option<usize> {
    STANDARD.decode(bytes).ok().map(|b| b.len())
}

fn event(id: &str, mut fields: Value) -> Value {
    fields["sessionId"] = json!(id);
    json!({"type":"webrtc.event","event":fields})
}

fn opened(id: &str) -> Value {
    event(id, json!({"type":"state","state":"open"}))
}
fn peer(id: &str, identity: &Value, status: &str) -> Value {
    event(id, json!({"type":"peer","pubkey":identity,"state":status}))
}

fn emit(mailbox: &Mailbox, record: &Value, message: Value) {
    mailbox.push(text(&record["windowId"]), message);
}

fn signal(state: &mut Value, kind: &str, id: &str, from: &Value, to: &Value) {
    state["signals"]
        .as_array_mut()
        .expect("signaling log")
        .push(json!({"kind":kind,"sessionId":id,"from":from,"to":to}));
}

fn add(values: &mut Value, v: &Value) {
    let list = values.as_array_mut().expect("WebRTC session set");
    if !list.contains(v) {
        list.push(v.clone());
    }
}

fn join(state: &mut Value, mailbox: &Mailbox, id: &str, other: &str) {
    let identity = state["sessions"][other]["identity"].clone();
    let record = &mut state["sessions"][id];
    add(&mut record["partners"], &json!(other));
    add(&mut record["peers"], &identity);
    if record["session"]["state"] == "connecting" {
        record["session"]["state"] = json!("open");
        emit(mailbox, record, opened(id));
    }
    emit(mailbox, record, peer(id, &identity, "joined"));
}

fn pair(state: &mut Value, mailbox: &Mailbox, id: &str, other: &str) {
    let a = state["sessions"][id]["identity"].clone();
    let b = state["sessions"][other]["identity"].clone();
    signal(state, "offer", id, &a, &b);
    signal(state, "answer", other, &b, &a);
    signal(state, "ice", id, &a, &b);
    signal(state, "ice", other, &b, &a);
    join(state, mailbox, other, id);
    join(state, mailbox, id, other);
}

fn compatible(a: &Value, b: &Value) -> bool {
    let left = &a["session"];
    let right = &b["session"];
    if a["windowId"] == b["windowId"]
        || right["state"] == "closed"
        || b["loopback"] == true
        || left["ordered"] != right["ordered"]
        || left["maxRetransmits"] != right["maxRetransmits"]
    {
        return false;
    }
    let ours = &left["scope"];
    let theirs = &right["scope"];
    if ours["type"] != theirs["type"] {
        return false;
    }
    if ours["type"] == "direct" {
        return ours["pubkey"] == b["identity"] && theirs["pubkey"] == a["identity"];
    }
    ours["room"] == theirs["room"] && allows(ours, &b["identity"]) && allows(theirs, &a["identity"])
}

fn allows(scope: &Value, identity: &Value) -> bool {
    scope["peers"]
        .as_array()
        .is_none_or(|peers| peers.contains(identity))
}

fn loopback(record: &Value) -> Option<Value> {
    let scope = &record["session"]["scope"];
    if scope["type"] == "direct" {
        return Some(scope["pubkey"].clone());
    }
    let key = &FIXTURES["MOCK_WEBRTC_LOOPBACK_PUBKEY"];
    allows(scope, key).then(|| key.clone())
}

fn answer(state: &mut Value, id: &str) -> Option<Value> {
    let record = &state["sessions"][id];
    if record["session"]["state"] != "connecting" {
        return None;
    }
    let remote = loopback(record)?;
    let local = record["identity"].clone();
    signal(state, "offer", id, &local, &remote);
    signal(state, "answer", id, &remote, &local);
    signal(state, "ice", id, &local, &remote);
    let record = &mut state["sessions"][id];
    record["session"]["state"] = json!("open");
    record["loopback"] = json!(true);
    record["peers"] = json!([remote]);
    Some(remote)
}

// A paired or manually answered session can supersede an earlier loopback timer.
// A close invalidates pending echoes even when the recipient window still exists.
pub(crate) fn on_due(state: &mut Value, message: &Value) -> bool {
    let id = text(&message["event"]["sessionId"]);
    match text(&message["event"]["type"]) {
        "state" => {
            if answer(state, id).is_none() {
                return false;
            }
            state["sessions"][id]["joining"] = json!(true);
            true
        }
        "peer" => state["sessions"][id]
            .as_object_mut()
            .is_some_and(|r| r.remove("joining").is_some()),
        _ => state["sessions"][id]["session"]["state"] == "open",
    }
}

fn request_scope(request: &Value) -> Result<Value, &'static str> {
    let input = &request["scope"];
    if !input.is_object() {
        return Err(INVALID);
    }
    let scope = match text(&input["type"]) {
        "direct" if !text(&input["pubkey"]).is_empty() => {
            json!({"type":"direct","pubkey":input["pubkey"]})
        }
        "room" if !text(&input["room"]).is_empty() => {
            let mut scope = json!({"type":"room","room":input["room"]});
            if let Some(peers) = input.get("peers") {
                if !peers
                    .as_array()
                    .is_some_and(|list| list.iter().all(Value::is_string))
                {
                    return Err("unsupported scope");
                }
                scope["peers"] = peers.clone();
            }
            scope
        }
        _ => return Err("unsupported scope"),
    };
    if ["channel", "protocol"]
        .iter()
        .any(|key| request.get(key).is_some_and(|v| !v.is_string()))
        || request.get("ordered").is_some_and(|v| !v.is_boolean())
        || request.get("maxRetransmits").is_some_and(|v| !v.is_u64())
    {
        return Err(INVALID);
    }
    Ok(scope)
}

fn window_identity(state: &mut Value, window: &str, settings: &Value) -> Value {
    if state["identities"][window].is_null() {
        let accounts = items(&FIXTURES["MOCK_ACCOUNTS"]);
        let next = state["identities"]
            .as_object()
            .expect("WebRTC identities")
            .len()
            % accounts.len();
        let fallback = &accounts[next]["pubkey"];
        state["identities"][window] = settings["identities"]
            .get(window)
            .filter(|v| v.is_string())
            .unwrap_or(fallback)
            .clone();
    }
    state["identities"][window].clone()
}

// Preserve web Map insertion order for multi-window rooms even with sorted JSON keys.
fn ordered_sessions(state: &Value) -> Vec<String> {
    let mut records: Vec<_> = state["sessions"]
        .as_object()
        .expect("WebRTC sessions")
        .iter()
        .collect();
    records.sort_by_key(|(_, record)| record["ordinal"].as_u64());
    records.into_iter().map(|(id, _)| id.clone()).collect()
}

fn session_id(rng: &mut crate::SeededRng, sessions: &Value) -> String {
    loop {
        let id = format!("sess-{}", rng.hex(8));
        if sessions.get(&id).is_none() {
            return id;
        }
    }
}

fn open(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let req = &c.message["request"];
    let scope = match request_scope(req) {
        Ok(scope) => scope,
        Err(reason) => return c.fail(reason),
    };
    let settings = options(c.options, "webrtc");
    let id = session_id(c.rng, &state["sessions"]);
    let mut session = json!({"id":id,"scope":scope,"channel":req["channel"].as_str().unwrap_or("data"),
        "state":"connecting","ordered":req["ordered"]!=false,
        "maxPayloadBytes":settings["maxPayloadBytes"].as_u64().unwrap_or(65536)});
    for key in ["protocol", "maxRetransmits"] {
        if let Some(value) = req.get(key) {
            session[key] = value.clone();
        }
    }
    let identity = window_identity(state, c.window_id, settings);
    let existing = ordered_sessions(state);
    let ordinal = existing
        .last()
        .and_then(|last| state["sessions"][last]["ordinal"].as_u64())
        .unwrap_or(0)
        + 1;
    let record = json!({"session":session,"windowId":c.window_id,"identity":identity,"peers":[],"partners":[],"loopback":false,"ordinal":ordinal});
    state["sessions"][&id] = record.clone();
    c.reply(json!({"session":session}));
    for other in existing {
        if compatible(&record, &state["sessions"][&other]) {
            pair(state, c.mailbox, &id, &other);
        }
    }
    if state["sessions"][&id]["session"]["state"] == "connecting"
        && settings["autoAnswer"] != false
        && let Some(remote) = loopback(&record)
    {
        let tick = settings["tickMs"].as_u64().unwrap_or(5);
        c.after(tick, opened(&id));
        c.after(tick, peer(&id, &remote, "joined"));
    }
}

fn payload(message: &Value) -> Option<(Value, usize)> {
    if message["type"] == "webrtc.sendBytes" {
        let bytes = message["bytes"].as_str()?;
        let size = mock_canonical_base64_length(bytes)?;
        Some((json!({"type":"bytes","bytes":bytes}), size))
    } else {
        let value = message.get("payload")?;
        Some((
            json!({"type":"message","payload":value}),
            value.to_string().len(),
        ))
    }
}

fn send(c: &mut MockRouteContext<'_>, state: &Value, id: &str) {
    let record = &state["sessions"][id];
    if record["session"]["state"] != "open" {
        return c.fail("session not open");
    }
    let Some((mut fields, size)) = payload(c.message) else {
        return c.fail(INVALID);
    };
    if size as u64
        > record["session"]["maxPayloadBytes"]
            .as_u64()
            .expect("WebRTC limit")
    {
        return c.fail("payload too large");
    }
    c.reply(json!({}));
    fields["from"] = record["identity"].clone();
    let recipients = items(&record["partners"])
        .iter()
        .map(|id| &state["sessions"][text(id)])
        .filter(|partner| partner["session"]["state"] == "open");
    for partner in recipients {
        let target = text(&partner["session"]["id"]);
        emit(c.mailbox, partner, event(target, fields.clone()));
    }
    if record["loopback"] == true {
        fields["from"] = record["peers"][0].clone();
        let tick = options(c.options, "webrtc")["tickMs"].as_u64().unwrap_or(5);
        c.after(tick, event(id, fields));
    }
}

fn close(state: &mut Value, mailbox: &Mailbox, id: &str, reason: Option<&str>) {
    let record = &mut state["sessions"][id];
    if record["session"]["state"] == "closed" {
        return;
    }
    record["session"]["state"] = json!("closed");
    if let Some(reason) = reason {
        emit(
            mailbox,
            record,
            event(id, json!({"type":"closed","reason":reason})),
        );
    }
    let identity = record["identity"].clone();
    let partners = std::mem::replace(&mut record["partners"], json!([]));
    for other in items(&partners) {
        let partner = &mut state["sessions"][text(other)];
        if partner["session"]["state"] == "closed" {
            continue;
        }
        partner["partners"]
            .as_array_mut()
            .expect("session partners")
            .retain(|v| v != id);
        partner["peers"]
            .as_array_mut()
            .expect("session peers")
            .retain(|v| v != &identity);
        emit(mailbox, partner, peer(text(other), &identity, "left"));
        if partner["session"]["scope"]["type"] == "direct" {
            close(state, mailbox, text(other), Some("peer disconnected"));
        }
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route == "webrtc.open" {
        return open(c, state);
    }
    let id = text(&c.message["sessionId"]);
    let record = &state["sessions"][id];
    if record["windowId"] != c.window_id || record["session"]["state"] == "closed" {
        return c.fail("session not found");
    }
    if c.route == "webrtc.close" {
        if c.message.get("reason").is_some_and(|v| !v.is_string()) {
            return c.fail(INVALID);
        }
        close(state, c.mailbox, id, None);
        c.reply(json!({}));
    } else {
        send(c, state, id);
    }
}

pub(super) fn destroy(state: &mut Value, window: &str, mailbox: &Mailbox) {
    for id in ordered_sessions(state) {
        if state["sessions"][&id]["windowId"] == window {
            close(state, mailbox, &id, None);
            state["sessions"]
                .as_object_mut()
                .expect("WebRTC sessions")
                .remove(&id);
        }
    }
    state["identities"]
        .as_object_mut()
        .expect("WebRTC identities")
        .remove(window);
}

pub(super) fn revoke(state: &mut Value, window: &str, mailbox: &Mailbox) {
    for id in ordered_sessions(state) {
        if state["sessions"][&id]["windowId"] == window {
            close(state, mailbox, &id, Some("policy denied"));
        }
    }
}

impl MockService {
    /// Answer a connecting session with its direct peer or the configured room loopback.
    pub fn webrtc_peer_answer(&self, id: &str) -> bool {
        if self.domain() != "webrtc" {
            return false;
        }
        let mut e = self.mock.lock();
        let Some(remote) = answer(&mut e.data, id) else {
            return false;
        };
        let record = &e.data["sessions"][id];
        emit(&e.mailbox, record, opened(id));
        emit(&e.mailbox, record, peer(id, &remote, "joined"));
        true
    }

    fn inject_peer_event(&self, id: &str, from: Option<&str>, mut fields: Value) -> bool {
        if self.domain() != "webrtc" {
            return false;
        }
        let e = self.mock.lock();
        let record = &e.data["sessions"][id];
        if record["session"]["state"] != "open" {
            return false;
        }
        let sender = from.map_or_else(|| record["peers"][0].clone(), Value::from);
        if !items(&record["peers"]).contains(&sender) {
            return false;
        }
        fields["from"] = sender;
        emit(&e.mailbox, record, event(id, fields));
        true
    }

    /// Inject an opaque payload from a joined peer. By default the first peer sends it.
    pub fn webrtc_peer_message(
        &self,
        id: &str,
        payload: impl Into<Value>,
        from: Option<&str>,
    ) -> bool {
        self.inject_peer_event(id, from, json!({"type":"message","payload":payload.into()}))
    }

    /// Inject canonical base64 from a joined peer as a binary event.
    pub fn webrtc_peer_bytes(&self, id: &str, bytes: &str, from: Option<&str>) -> bool {
        mock_canonical_base64_length(bytes).is_some()
            && self.inject_peer_event(id, from, json!({"type":"bytes","bytes":bytes}))
    }

    /// Simulate the remote peer leaving, then close the local session.
    pub fn webrtc_peer_leave(&self, id: &str, reason: Option<&str>) -> bool {
        if self.domain() != "webrtc" {
            return false;
        }
        let mut e = self.mock.lock();
        let record = &e.data["sessions"][id];
        if record["session"]["state"] != "open" {
            return false;
        }
        for key in items(&record["peers"]) {
            emit(&e.mailbox, record, peer(id, key, "left"));
        }
        e.data["sessions"][id]["peers"] = json!([]);
        let mailbox = e.mailbox.clone();
        close(
            &mut e.data,
            &mailbox,
            id,
            Some(reason.unwrap_or("peer disconnected")),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_seeded_rng;

    #[test]
    fn seeded_ids_do_not_replace_an_existing_session() {
        let mut rng = create_seeded_rng(1);
        let mut repeated = rng.clone();
        let occupied = session_id(&mut rng, &json!({}));
        let sessions = json!({(occupied.clone()):{"windowId":"another"}});
        assert_ne!(session_id(&mut repeated, &sessions), occupied);
    }
}
