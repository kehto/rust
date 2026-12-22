use crate::{
    FIXTURES, MockNostrStore, MockRouteContext, MockService,
    handler::{Engine, Pending},
    is_hex, matches_nostr_filter, mock_hex, normalize_filters, resolve_mock_user,
    store::{strings, text},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Compute NIP-65 destinations. Reading an author uses that author's write relays.
pub fn resolve_mock_relay_plan(store: &MockNostrStore, authors: &[&str], direction: &str) -> Value {
    let mut relays = vec![];
    let mut missing = vec![];
    let flag = if direction == "write" {
        "read"
    } else {
        "write"
    };
    for author in authors {
        let Some(list) = store.relay_list(author) else {
            missing.push(author);
            continue;
        };
        for r in list {
            if r[flag] == true && !relays.contains(&r["url"]) {
                relays.push(r["url"].clone());
            }
        }
    }
    let mut plan = if relays.is_empty() {
        json!({"relays":FIXTURES["MOCK_FALLBACK_RELAYS"],"source":"fallback"})
    } else {
        json!({"relays":relays,"source":"nip65"})
    };
    if !missing.is_empty() {
        plan["missingAuthors"] = json!(missing);
    }
    plan
}

/// Validate a simulated explicit destination. This mock never opens a socket.
pub fn is_allowed_mock_relay(input: &str) -> bool {
    let Ok(url) = url::Url::parse(input) else {
        return false;
    };
    let Some(host) = url.host() else {
        return false;
    };
    if !matches!(url.scheme(), "ws" | "wss")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    match host {
        url::Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.');
            domain != "localhost" && !domain.ends_with(".localhost")
        }
        url::Host::Ipv4(ip) => {
            !ip.is_private() && !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified()
        }
        url::Host::Ipv6(ip) => {
            ip.to_ipv4_mapped().is_none()
                && !ip.is_loopback()
                && !ip.is_unique_local()
                && !ip.is_unicast_link_local()
                && !ip.is_unspecified()
        }
    }
}

fn resolve(c: &mut MockRouteContext<'_>) {
    let target = &c.message["target"];
    let mut authors = strings(&target["authors"]).collect::<Vec<_>>();
    if let Some(pk) = target["pubkey"].as_str() {
        authors.push(pk);
    }
    let plan = resolve_mock_relay_plan(c.store, &authors, text(&target["direction"]));
    let mut result = json!({"plan":plan});
    if authors.is_empty() {
        result["error"] = json!(if target.is_object() {
            "no authors"
        } else {
            "invalid filter"
        });
    }
    c.reply(result);
}

fn get_event(c: &mut MockRouteContext<'_>) {
    let id = text(&c.message["eventId"]);
    if !is_hex(id, 64) {
        return c.fail("invalid filter");
    }
    let Some(event) = c.store.get(id) else {
        return c.fail("not found");
    };
    let mut response = json!({"result":c.store.to_result(&event)});
    if c.message["options"]["author"]
        .as_str()
        .is_some_and(|author| c.store.relay_list(author).is_none())
    {
        response["incomplete"] = json!(true);
    }
    c.reply(response);
}

fn destinations(store: &MockNostrStore, user: &str, options: &Value) -> Option<Value> {
    let mut relays = json!({});
    if options["toOutbox"] != false {
        for url in strings(&resolve_mock_relay_plan(store, &[user], "read")["relays"]) {
            relays[url] = json!(true);
        }
    }
    for author in strings(&options["toInboxes"]) {
        for entry in store.relay_list(author)? {
            if entry["read"] == true {
                relays[text(&entry["url"])] = json!(true);
            }
        }
    }
    for url in strings(&options["relays"]) {
        if relays.get(url).is_none() {
            relays[url] = json!(is_allowed_mock_relay(url));
        }
    }
    Some(relays)
}

fn signed_envelope(event: &Value) -> bool {
    is_hex(text(&event["id"]), 64) && is_hex(text(&event["pubkey"]), 64) && event["sig"].is_string()
}

// A query executes through a temporary reader. The runtime can also pass
// its signed encrypted event through the ordinary publish route. Never
// turn an unsigned template into a plain publish under an encrypted plan.
pub(crate) fn relay_plan_matches(operation: &str, message: &Value) -> bool {
    match (operation, text(&message["type"])) {
        ("subscribe" | "query", "relay.subscribe")
        | ("query", "relay.query")
        | ("publish", "relay.publish")
        | ("publishEncrypted", "relay.publishEncrypted") => true,
        ("publishEncrypted", "relay.publish") => signed_envelope(&message["event"]),
        _ => false,
    }
}

fn publish(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let outbox = c.route == "outbox.publish";
    let encrypted = c.route == "relay.publishEncrypted";
    let user = text(&state["user"]);
    let template = &c.message["event"];
    let signed = !outbox && !encrypted && signed_envelope(template);
    let recipient = text(&c.message["recipient"]);
    let encryption = c.message["encryption"].as_str().unwrap_or("nip44");
    if encrypted && !is_hex(recipient, 64) {
        return c.reply(json!({"ok":false,"error":"missing recipient"}));
    }
    if encrypted && !matches!(encryption, "nip44" | "nip04") {
        return c.reply(
            json!({"ok":false,"error":format!("unsupported encryption scheme: {encryption}")}),
        );
    }
    if !template["kind"].is_i64() {
        return c.reply(
            json!({"ok":false,"error":if outbox{"invalid filter"}else{"invalid event template"}}),
        );
    }
    if user.is_empty() && !signed {
        return c.reply(
            json!({"ok":false,"error":if outbox{"publish denied"}else{"no signer configured"}}),
        );
    }
    let mut result = json!({"ok":true});
    if outbox {
        let Some(relays) = destinations(c.store, user, &c.message["options"]) else {
            return c.reply(json!({"ok":false,"error":"relay list unavailable"}));
        };
        result["relays"] = relays;
    }
    let mut event = if signed {
        template.clone()
    } else {
        c.store.sign(template, user)
    };
    let original = encrypted.then(|| event.clone());
    if encrypted {
        let plaintext = text(&event["content"]);
        let cipher = mock_hex(&format!("cipher:{recipient}:{plaintext}"), 64);
        state["plaintext"][text(&event["id"])] = json!(plaintext);
        event["content"] = json!(format!("{encryption}:{cipher}"));
    }
    state["published"]
        .as_array_mut()
        .expect("published event log")
        .push(event.clone());
    c.store
        .add_for(&event, original.as_ref(), c.listeners.values());
    result["eventId"] = event["id"].clone();
    result["event"] = event;
    c.reply(result);
}

fn observed(event: &Value, hints: &[String], relay: Option<&str>) -> Option<Value> {
    if let Some(relay) = relay {
        if !hints.iter().any(|url| url == relay) {
            return None;
        }
        return Some(json!({"event":event,"sidecar":{"relayHints":[relay]}}));
    }
    Some(json!({"event":event,"sidecar":{"relayHints":hints}}))
}

fn subscribe(
    c: &mut MockRouteContext<'_>,
    state: &mut Value,
    filters: &[Value],
    relay: Option<&str>,
    domain: &str,
) {
    let id = text(&c.message["subId"]);
    discard_replay(c.pending, c.window_id, Some(id));
    let target = c.target();
    let mut record = json!({"windowId":c.window_id,"subId":id,"filters":filters});
    if let Some(url) = relay {
        record["relay"] = json!(url);
    }
    state["subscriptions"][c.window_id][id] = record;
    let kind = format!("{domain}.event");
    let key = (c.window_id.to_owned(), id.to_owned());
    let sub_id = id.to_owned();
    let scoped = relay.map(str::to_owned);
    let filters = filters.to_vec();
    let listener = c.store.on_event(move |event, hints| {
        if filters
            .iter()
            .any(|filter| matches_nostr_filter(event, filter))
            && let Some(result) = observed(event, hints, scoped.as_deref())
        {
            target.send(json!({"type":kind,"subId":sub_id,"result":result}), false);
        }
    });
    c.listeners.insert(key, listener);
}

fn collect(c: &mut MockRouteContext<'_>, state: &mut Value, domain: &str) {
    let outbox = domain == "outbox";
    let subscription = c.route.ends_with(".subscribe");
    let id = text(&c.message["subId"]);
    if subscription && id.is_empty() {
        return;
    }
    let Some(filters) = normalize_filters(&c.message["filters"]) else {
        let reason = if outbox {
            "invalid filter"
        } else {
            "invalid filters"
        };
        if subscription {
            return c.push(json!({"type":format!("{domain}.closed"),"reason":reason,"subId":id}));
        }
        return c.reply(json!({"events":[],"error":reason}));
    };
    let relay = c.message["relay"]
        .as_str()
        .filter(|url| !outbox && !url.is_empty());
    let mut events = c.store.query(&filters);
    if outbox && let Some(limit) = c.message["options"]["limit"].as_u64() {
        events.truncate(limit as usize);
    }
    let results = events
        .iter_mut()
        .filter_map(|event| {
            if !outbox && let Some(content) = state["plaintext"].get(text(&event["id"])) {
                event["content"] = content.clone();
            }
            observed(event, &c.store.hints_for(event), relay)
        })
        .collect::<Vec<_>>();
    if subscription {
        subscribe(c, state, &filters, relay, domain);
        for result in results {
            c.push(json!({"type":format!("{domain}.event"),"subId":id,"result":result}));
        }
        if !outbox {
            c.push(json!({"type":"relay.eose","subId":id}));
        }
    } else {
        let mut response = json!({"events":results});
        if outbox
            && filters
                .iter()
                .flat_map(|f| strings(&f["authors"]))
                .chain(strings(&c.message["options"]["authors"]))
                .any(|author| c.store.relay_list(author).is_none())
        {
            response["incomplete"] = json!(true);
        }
        c.reply(response);
    }
}

// A delayed event or terminal message for the old reader must never reach a
// replacement, even if both readers share the same caller-chosen subId.
fn discard_replay(pending: &mut Vec<Pending>, window: &str, id: Option<&str>) {
    pending.retain(|entry| {
        if entry.window_id() != window {
            return true;
        }
        match entry.message["subId"].as_str() {
            Some(sub_id) => id.is_some_and(|retired| retired != sub_id),
            None => true,
        }
    });
}

fn remove_sub(
    state: &mut Value,
    listeners: &mut BTreeMap<(String, String), crate::EventListener>,
    pending: &mut Vec<Pending>,
    window: &str,
    id: &str,
) -> bool {
    discard_replay(pending, window, Some(id));
    if let Some(subs) = state["subscriptions"][window].as_object_mut() {
        subs.remove(id);
    }
    listeners.remove(&(window.into(), id.into())).is_some()
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let domain = if c.route.starts_with("outbox.") {
        "outbox"
    } else {
        "relay"
    };
    match c.route {
        "outbox.getEvent" => get_event(c),
        "outbox.resolveRelays" => resolve(c),
        "outbox.publish" | "relay.publish" | "relay.publishEncrypted" => publish(c, state),
        "outbox.close" | "relay.close" => {
            let id = text(&c.message["subId"]);
            if !id.is_empty() {
                remove_sub(state, c.listeners, c.pending, c.window_id, id);
                c.push(json!({"type":format!("{domain}.closed"),"subId":id}));
            }
        }
        _ => collect(c, state, domain),
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["subscriptions"]
        .as_object_mut()
        .expect("subscription table")
        .remove(window);
}
pub(super) fn revoke(domain: &str, engine: &mut Engine, window: &str) {
    let reason = if domain == "relay" {
        "denied: relay:read"
    } else {
        "policy denied"
    };
    discard_replay(&mut engine.pending, window, None);
    engine.listeners.retain(|(owner, id), _| {
        if owner != window {
            return true;
        }
        engine.mailbox.push(
            window,
            json!({"type":format!("{domain}.closed"),"subId":id,"reason":reason}),
        );
        false
    });
    destroy(&mut engine.data, window);
}

impl MockService {
    /// Publish an event as a named fixture author. Live subscriptions observe the change.
    pub fn inject(&self, template: &Value, author: &str) -> Value {
        let store = self.mock.lock().store.clone();
        store.publish(template, &resolve_mock_user(Some(author)))
    }
    /// Close one outstanding relay or outbox subscription and send the terminal event.
    pub fn close_subscription(&self, window: &str, id: &str, reason: Option<&str>) -> bool {
        if !matches!(self.domain(), "relay" | "outbox") {
            return false;
        }
        let mut engine = self.mock.lock();
        let e = &mut *engine;
        if !remove_sub(&mut e.data, &mut e.listeners, &mut e.pending, window, id) {
            return false;
        }
        let mut msg = json!({"type":format!("{}.closed",self.domain()),"subId":id});
        if let Some(reason) = reason {
            msg["reason"] = json!(reason);
        }
        e.mailbox.push(window, msg)
    }
}
