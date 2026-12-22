use super::increment;
use crate::{
    MockNostrStore, MockRouteContext, MockService, resolve_mock_user,
    store::{items, text},
};
use serde_json::{Value, json};

/// Parse the profile fields exposed by NAP-IDENTITY, discarding malformed fields.
pub fn parse_mock_profile(content: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(content).ok()?;
    let fields = value.as_object()?;
    let mut profile = json!({});
    for key in [
        "name",
        "displayName",
        "about",
        "picture",
        "banner",
        "nip05",
        "lud16",
        "website",
    ] {
        if fields.get(key).is_some_and(Value::is_string) {
            profile[key] = value[key].clone();
        }
    }
    if value["display_name"].is_string() {
        profile["displayName"] = value["display_name"].clone();
    }
    Some(profile)
}

fn tags(store: &MockNostrStore, user: &str, kind: u64, names: &[&str]) -> Vec<Value> {
    let Some(event) = store.latest(kind, user, None) else {
        return vec![];
    };
    items(&event["tags"])
        .iter()
        .filter(|t| names.contains(&text(&t[0])) && t[1].is_string())
        .map(|t| t[1].clone())
        .collect()
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    super::remember(&mut state["windows"], c.window_id);
    let user = text(&state["user"]);
    let list = |kind, names: &[&str]| tags(c.store, user, kind, names);
    let account_list = |key: &str| {
        if user.is_empty() {
            json!([])
        } else {
            state[key].clone()
        }
    };
    let result = match c.route {
        "identity.getPublicKey" => json!({"pubkey":user}),
        "identity.getRelays" => {
            let mut relays = json!({});
            for item in c.store.relay_list(user).unwrap_or_default() {
                relays[text(&item["url"])] = json!({"read":item["read"],"write":item["write"]});
            }
            json!({"relays":relays})
        }
        "identity.getProfile" => {
            let profile = c
                .store
                .latest(0, user, None)
                .and_then(|event| parse_mock_profile(text(&event["content"])));
            json!({"profile":profile})
        }
        "identity.getFollows" => json!({"pubkeys":list(3,&["p"])}),
        "identity.getMutes" => json!({"pubkeys":list(10000,&["p"])}),
        "identity.getBlocked" => json!({"pubkeys":[]}),
        "identity.getBadges" => json!({"badges":account_list("badges")}),
        "identity.getZaps" => json!({"zaps":account_list("zaps")}),
        _ => {
            let entries = match text(&c.message["listType"]) {
                "bookmarks" => list(10003, &["e", "a", "t", "r"]),
                "interests" => list(10015, &["t", "a"]),
                "pins" | "pinned" => list(10001, &["e"]),
                "mutes" => list(10000, &["p"]),
                "communities" => list(10004, &["a"]),
                "emojis" => list(10030, &["emoji", "a"]),
                _ => return c.reply(json!({"entries":[],"error":"unsupported list type"})),
            };
            json!({"entries":entries})
        }
    };
    c.reply(result);
}

impl MockService {
    /// Set a social service's current account. The identity service also broadcasts changes.
    pub fn sign_in(&self, user: &str) {
        if !matches!(
            self.domain(),
            "identity" | "common" | "lists" | "relay" | "outbox"
        ) {
            return;
        }
        let mut engine = self.mock.lock();
        let user = resolve_mock_user(Some(user));
        engine.data["user"] = json!(user);
        if self.domain() == "identity" {
            for window in engine.mailbox.targets() {
                engine
                    .mailbox
                    .push(&window, json!({"type":"identity.changed","pubkey":user}));
            }
        }
    }
    /// Clear the current identity and notify eligible identity subscribers.
    pub fn sign_out(&self) {
        self.sign_in("");
    }
    /// Replace the next count query with a one-shot failure.
    pub fn fail_next(&self, error: &str, reason: Option<&str>) {
        if self.domain() != "count" {
            return;
        }
        let mut failure = json!({"ok":false,"error":error});
        if let Some(reason) = reason {
            failure["reason"] = json!(reason);
        }
        self.mock.lock().data["pendingFailure"] = failure;
    }
}

/// Return a diagnostic for a malformed COUNT filter, or `None` if it is valid.
pub fn validate_count_filter(filter: &Value) -> Option<String> {
    let Some(object) = filter.as_object() else {
        return Some("filter must be an object".into());
    };
    for (field, v) in object {
        match field.as_str() {
            "since" | "until" | "limit" => {
                if !v.is_u64() {
                    return Some(format!("{field} must be a non-negative integer"));
                }
            }
            key if matches!(key, "ids" | "authors" | "kinds")
                || (key.len() == 2
                    && key.starts_with('#')
                    && key.as_bytes()[1].is_ascii_alphabetic()) =>
            {
                let valid = if key == "kinds" {
                    Value::is_u64
                } else {
                    Value::is_string
                };
                if items(v).is_empty() || !items(v).iter().all(valid) {
                    return Some(format!("{field} must be a non-empty list"));
                }
            }
            _ => return Some(format!("unknown filter field {field}")),
        }
    }
    None
}

pub(super) fn count(c: &mut MockRouteContext<'_>, state: &mut Value) {
    increment(&mut state["queries"]);
    if let Some(failure) = state
        .as_object_mut()
        .expect("count state")
        .remove("pendingFailure")
    {
        return c.reply(failure);
    }
    let filters = items(&c.message["filters"]);
    if filters.is_empty() {
        return c.reply(json!({
            "ok": false,
            "error": "invalid-filter",
            "reason": "count.query requires a non-empty filters array"
        }));
    }
    for (i, f) in filters.iter().enumerate() {
        if let Some(problem) = validate_count_filter(f) {
            return c.reply(json!({"ok":false,"error":"invalid-filter","reason":format!("filter {i}: {problem}")}));
        }
    }
    let limit = state["maxFilters"].as_u64().unwrap_or(16);
    if filters.len() as u64 > limit {
        return c.reply(json!({
            "ok": false,
            "error": "too-expensive",
            "reason": format!("count.query accepts at most {limit} filters")
        }));
    }
    let mut filters = filters.to_vec();
    for f in &mut filters {
        f.as_object_mut()
            .expect("validated count filter")
            .remove("limit");
    }
    let mut result = json!({"ok":true,"count":c.store.query(&filters).len()});
    if !items(&state["relays"]).is_empty() {
        result["relays"] = state["relays"].clone();
    }
    c.reply(result);
}
