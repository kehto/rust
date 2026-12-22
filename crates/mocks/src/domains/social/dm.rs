//! NAP-DM draft PR 74 (2c4e442). The mock simulates an inbox in memory.
//! No direct messages are signed, transmitted or published as Nostr events.

use crate::{
    FIXTURES, MockOptions, MockRouteContext, MockService, find_mock_account,
    handler::Mailbox,
    is_hex, mock_hex,
    store::{items, strings, text},
};
use serde_json::{Value, json};
use std::cmp::Reverse;

fn peer(account: &Value) -> Value {
    json!({
        "pubkey":account["pubkey"],
        "label":account["displayName"],
        "avatar":format!("https://avatars.example.org/{}.png",text(&account["name"])),
    })
}

fn received_id(thread: &str, index: usize) -> String {
    mock_hex(&format!("dm:{thread}:{index}"), 32)
}

pub(crate) fn initial(state: &mut Value, options: &MockOptions) {
    state["_order"] = json!([]);
    let Some(settings) = options.overrides.get("dm") else {
        return;
    };
    state["available"] = json!(settings["available"].as_bool().unwrap_or(true));
    let Some(owner) = find_mock_account(text(&settings["owner"])) else {
        return;
    };
    // Rebind the seeded conversations to the chosen owner. Preserve the
    // captured prose, timestamps, unread counts and relative account order.
    let accounts = items(&FIXTURES["MOCK_ACCOUNTS"]);
    let mut reordered = vec![owner];
    reordered.extend(accounts.iter().filter(|account| *account != owner));
    let replacement = |pubkey: &Value| {
        let i = accounts
            .iter()
            .position(|a| a["pubkey"] == *pubkey)
            .expect("fixture account");
        reordered[i]
    };
    state["owner"] = owner.clone();
    let mut messages = state["messages"].take();
    let mut history = json!({});
    for thread in state["conversations"]
        .as_array_mut()
        .expect("seed conversations")
    {
        let mut lines = messages[text(&thread["id"])].take();
        if thread["kind"] == "direct" {
            let other = replacement(&thread["participants"][1]["pubkey"]);
            thread["id"] = json!(format!("conv-{}", text(&other["name"])));
        }
        for member in thread["participants"].as_array_mut().expect("seed members") {
            *member = peer(replacement(&member["pubkey"]));
        }
        let id = text(&thread["id"]);
        for (index, line) in lines
            .as_array_mut()
            .expect("seed messages")
            .iter_mut()
            .enumerate()
        {
            line["senderPubkey"] = replacement(&line["senderPubkey"])["pubkey"].clone();
            line["conversationId"] = json!(id);
            line["id"] = json!(received_id(id, index));
        }
        history[id] = lines;
    }
    state["messages"] = history;
}

fn status(state: &Value) -> Value {
    if state["available"] == true {
        json!({"available":true,"ownerPubkey":state["owner"]["pubkey"],"implementations":["mock"],
            "capabilities":["direct","group","history","live"]})
    } else {
        json!({"available":false,"implementations":[],"capabilities":[]})
    }
}

// The web mock parses the leading decimal digits after JavaScript whitespace.
// ECMAScript includes the byte-order mark and excludes NEXT LINE.
fn offset(cursor: &Value) -> Option<usize> {
    let source = cursor
        .as_str()?
        .trim_start_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
    let digits = source.strip_prefix(['+', '-']).unwrap_or(source);
    let len = digits.bytes().take_while(u8::is_ascii_digit).count();
    let value = digits[..len].parse::<f64>().ok()?;
    // Number.isInteger rejects infinity. A finite offset beyond usize::MAX
    // saturates on conversion and simply yields an empty page.
    (value.is_finite() && (!source.starts_with('-') || value == 0.0)).then_some(value as usize)
}

fn page_size(value: &Value) -> Option<usize> {
    let number = value.as_f64()?;
    (number >= 0.0 && number.fract() == 0.0).then_some(number as usize)
}

fn page(c: &MockRouteContext<'_>, state: &Value) -> Result<Value, &'static str> {
    let start = match c.message.get("cursor") {
        Some(cursor) => offset(cursor).ok_or("invalid request")?,
        None => 0,
    };
    let limit = match c.message.get("limit") {
        Some(limit) => page_size(limit).ok_or("invalid request")?,
        None => c
            .options
            .overrides
            .get("dm")
            .and_then(|o| page_size(&o["pageSize"]))
            .unwrap_or(20),
    };
    let end = start.saturating_add(limit);
    let (field, entries) = if c.route == "dm.messages" {
        let id = c.message["conversationId"]
            .as_str()
            .ok_or("invalid request")?;
        let messages = state["messages"].get(id).ok_or("not found")?;
        ("messages", items(messages).iter().rev().collect::<Vec<_>>())
    } else {
        let mut threads: Vec<_> = items(&state["conversations"]).iter().collect();
        threads.sort_by_key(|t| Reverse(t["updatedAt"].as_u64()));
        ("conversations", threads)
    };
    let mut response =
        json!({ (field):entries.get(start..end.min(entries.len())).unwrap_or_default() });
    if end < entries.len() {
        response["cursor"] = json!(end.to_string());
    }
    Ok(response)
}

fn thread_id(state: &Value, id: &str) -> Option<String> {
    state["messages"].get(id).map(|_| id.to_owned())
}

fn find_or_create(state: &mut Value, recipients: &[&Value], id: impl FnOnce() -> String) -> String {
    if let [other] = recipients
        && let Some(thread) = items(&state["conversations"]).iter().find(|t| {
            t["kind"] == "direct"
                && items(&t["participants"])
                    .iter()
                    .any(|p| p["pubkey"] == other["pubkey"])
        })
    {
        return text(&thread["id"]).to_owned();
    }
    let id = id();
    let mut participants = vec![peer(&state["owner"])];
    participants.extend(recipients.iter().map(|member| peer(member)));
    let kind = if recipients.len() == 1 {
        "direct"
    } else {
        "group"
    };
    state["conversations"]
        .as_array_mut()
        .expect("conversations")
        .push(json!({"id":id,"kind":kind,"participants":participants,"unread":0}));
    state["messages"][&id] = json!([]);
    id
}

fn append(state: &mut Value, message: &Value) {
    let id = text(&message["conversationId"]);
    state["messages"][id]
        .as_array_mut()
        .expect("known thread")
        .push(message.clone());
    let thread = state["conversations"]
        .as_array_mut()
        .expect("conversations")
        .iter_mut()
        .find(|thread| thread["id"] == id)
        .expect("known thread");
    thread["updatedAt"] = message["createdAt"].clone();
    if message["status"] == "received" {
        crate::domains::increment(&mut thread["unread"]);
    }
}

fn deliver(mailbox: &Mailbox, state: &Value, message: &Value) {
    for id in strings(&state["_order"]) {
        let sub = &state["subscriptions"][id];
        if sub
            .get("conversationId")
            .is_none_or(|filter| *filter == message["conversationId"])
        {
            mailbox.push(
                text(&sub["windowId"]),
                json!({"type":"dm.message","subscriptionId":id,"message":message}),
            );
        }
    }
}

fn send(c: &mut MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let content = text(&c.message["content"]);
    let recipients = items(&c.message["recipients"]);
    if content.is_empty()
        || recipients.is_empty()
        || c.message
            .get("conversationId")
            .is_some_and(|id| !id.is_string())
    {
        return Err("invalid request");
    }
    let members = recipients
        .iter()
        .map(|value| {
            let key = text(value);
            find_mock_account(key)
                .filter(|a| is_hex(key, 64) && a["pubkey"] != state["owner"]["pubkey"])
                .ok_or("invalid recipient")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let thread = match c.message["conversationId"].as_str() {
        Some(id) => thread_id(state, id).ok_or("not found")?,
        None => find_or_create(state, &members, || format!("conv-{}", c.rng.hex(8))),
    };
    // clientMessageId is advisory. As in the web mock, each successful send
    // receives a fresh deterministic message ID from the seeded generator.
    let message = json!({
        "id":format!("msg-{}",c.rng.hex(16)), "conversationId":thread,
        "senderPubkey":state["owner"]["pubkey"], "createdAt":c.now_ms/1000,
        "content":content,"status":"sent"
    });
    append(state, &message);
    Ok(json!({"ok":true,"message":message}))
}

fn subscribe(c: &mut MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let mut sub = json!({"windowId":c.window_id});
    if let Some(value) = c.message.get("conversationId") {
        let id = value.as_str().ok_or("invalid request")?;
        sub["conversationId"] = json!(thread_id(state, id).ok_or("not found")?);
    }
    let id = format!("live-{}", c.rng.hex(8));
    sub["subscriptionId"] = json!(id);
    state["subscriptions"][&id] = sub;
    state["_order"]
        .as_array_mut()
        .expect("subscription order")
        .push(json!(id));
    Ok(json!({"subscriptionId":id}))
}

fn unsubscribe(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let id = text(&c.message["subscriptionId"]);
    if state["subscriptions"][id]["windowId"] != c.window_id {
        return Err("not found");
    }
    state["subscriptions"]
        .as_object_mut()
        .expect("subscriptions")
        .remove(id);
    state["_order"]
        .as_array_mut()
        .expect("subscription order")
        .retain(|value| value != id);
    Ok(json!({"ok":true}))
}

pub(crate) fn destroy(state: &mut Value, window: &str) {
    let subscriptions = state["subscriptions"]
        .as_object_mut()
        .expect("subscriptions");
    subscriptions.retain(|_, sub| sub["windowId"] != window);
    let mut order = state["_order"].take();
    order
        .as_array_mut()
        .expect("subscription order")
        .retain(|value| state["subscriptions"].get(text(value)).is_some());
    state["_order"] = order;
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let result = match c.route {
        "dm.status" => Ok(status(state)),
        "dm.unsubscribe" => unsubscribe(c, state),
        _ if state["available"] != true => Err("unavailable"),
        "dm.subscribe" => subscribe(c, state),
        "dm.send" => send(c, state),
        _ => page(c, state),
    };
    match result {
        Err(code) => c.fail(code),
        Ok(response) => {
            let message = (c.route == "dm.send").then(|| response["message"].clone());
            c.reply(response);
            if let Some(message) = message {
                deliver(c.mailbox, state, &message);
            }
        }
    }
}

impl MockService {
    /// Toggle direct-message availability. Existing subscriptions remain
    /// registered until the caller unsubscribes or the host revokes access.
    pub fn set_available(&self, available: bool) {
        if self.domain() == "dm" {
            self.mock.lock().data["available"] = json!(available);
        }
    }

    /// Simulate a received message from another fixture account.
    ///
    /// ```
    /// use kehto_mocks::create_mock_dm_service;
    /// let dm = create_mock_dm_service(Default::default());
    /// let message = dm.receive_dm("bob", "hello", None).unwrap();
    /// assert_eq!(message["conversationId"], "conv-bob");
    /// ```
    pub fn receive_dm(
        &self,
        from: &str,
        content: &str,
        conversation_id: Option<&str>,
    ) -> Option<Value> {
        if self.domain() != "dm" {
            return None;
        }
        let sender = find_mock_account(from)?;
        let mut engine = self.mock.lock();
        if sender["pubkey"] == engine.data["owner"]["pubkey"] {
            return None;
        }
        let id = match conversation_id {
            Some(id) => thread_id(&engine.data, id)?,
            None => find_or_create(&mut engine.data, &[sender], || {
                format!("conv-{}", text(&sender["name"]))
            }),
        };
        let index = items(&engine.data["messages"][&id]).len();
        let message = json!({
            "id":received_id(&id,index),"conversationId":id,"senderPubkey":sender["pubkey"],
            "createdAt":engine.now_ms/1000,"content":content,"status":"received"
        });
        append(&mut engine.data, &message);
        deliver(&engine.mailbox, &engine.data, &message);
        Some(message)
    }
}
