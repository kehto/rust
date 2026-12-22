//! NAP-COMMON (draft PR 67, 8cd0eae). All writes are synthetic publications.

use crate::{
    MockRouteContext, is_hex,
    store::{items, text},
};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use unicode_segmentation::UnicodeSegmentation;

use super::{nip19, publish, result};

/// Normalize kind-0 metadata, preserving unknown fields.
///
/// ```
/// use kehto_mocks::parse_common_profile;
/// let profile = parse_common_profile(r#"{"display_name":"Alice","color":"red"}"#).unwrap();
/// assert_eq!(profile["displayName"], "Alice");
/// assert_eq!(profile["color"], "red");
/// ```
pub fn parse_common_profile(content: &str) -> Option<Value> {
    let mut value: Value = serde_json::from_str(content).ok()?;
    let fields = value.as_object_mut()?;
    if let Some(name @ Value::String(_)) = fields.remove("display_name") {
        fields.insert("displayName".into(), name);
    }
    Some(value)
}

fn profile(c: &MockRouteContext<'_>) -> Value {
    let target = text(&c.message["target"]);
    let Some(pubkey) = nip19::pubkey(target).or_else(|| {
        let decoded = nip19::decode(target).ok()?;
        (decoded["nip19Type"] == "nprofile").then(|| text(&decoded["pubkey"]).to_owned())
    }) else {
        return json!({"ok":false,"pubkey":"","error":"invalid-profile-target"});
    };
    match c.store.latest(0, &pubkey, None) {
        Some(event) => json!({
            "ok":true,"pubkey":pubkey,
            "profile":parse_common_profile(text(&event["content"])),
            "result":c.store.to_result(&event)
        }),
        None => json!({"ok":true,"pubkey":pubkey,"profile":null}),
    }
}

fn follows(c: &MockRouteContext<'_>, user: &str) -> Value {
    if user.is_empty() {
        return json!({"ok":false,"pubkeys":[],"error":"not-signed-in"});
    }
    let current = c.store.latest(3, user, None).unwrap_or_default();
    let pubkeys: Vec<_> = items(&current["tags"])
        .iter()
        .filter(|tag| tag[0] == "p" && is_hex(text(&tag[1]), 64))
        .map(|tag| &tag[1])
        .collect();
    json!({"ok":true,"pubkeys":pubkeys})
}

fn change_follows(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let targets: Vec<_> = items(&c.message["pubkeys"])
        .iter()
        .map(|value| nip19::npub(text(value)).ok_or("invalid-pubkey"))
        .collect::<Result<_, _>>()?;
    if targets.is_empty() {
        return Err("invalid-pubkey");
    }
    let current = c
        .store
        .latest(3, text(&state["user"]), None)
        .unwrap_or_default();
    let mut tags = items(&current["tags"]).to_vec();
    let before = tags.len();
    if c.route == "common.follow" {
        for target in targets {
            if !tags.iter().any(|tag| tag[0] == "p" && tag[1] == target) {
                tags.push(json!(["p", target]));
            }
        }
    } else {
        tags.retain(|tag| tag[0] != "p" || !targets.iter().any(|p| tag[1] == *p));
    }
    if tags.len() == before {
        return Ok(if current.is_null() {
            json!({"ok":true})
        } else {
            result(&current)
        });
    }
    Ok(result(&publish(
        c,
        state,
        3,
        tags,
        text(&current["content"]),
    )))
}

fn shortcode(reaction: &str) -> Option<&str> {
    let name = reaction.strip_prefix(':')?.strip_suffix(':')?;
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then_some(name)
}

fn react(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    static EMOJI: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\p{Extended_Pictographic}").expect("Unicode emoji property"));
    let id = text(&c.message["targetEventId"]);
    let target = c
        .store
        .get(id)
        .filter(|_| is_hex(id, 64))
        .ok_or("invalid-target")?;
    let hint = c
        .store
        .hints_for(&target)
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut tags = vec![
        json!(["e", id, hint]),
        json!(["p", target["pubkey"]]),
        json!(["k", target["kind"].to_string()]),
    ];
    let reaction = text(&c.message["reaction"]);
    let name = shortcode(reaction);
    if let Some(href) = c.message.get("customEmojiHref") {
        let name = name.ok_or("invalid-reaction")?;
        if text(href).is_empty() {
            return Err("invalid-reaction");
        }
        tags.push(json!(["emoji", name, href]));
    } else if !matches!(reaction, "+" | "-")
        && name.is_none()
        && !(reaction.graphemes(true).count() == 1 && EMOJI.is_match(reaction))
    {
        return Err("invalid-reaction");
    }
    Ok(result(&publish(c, state, 7, tags, reaction)))
}

fn report(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let reason = text(&c.message["reason"]);
    if !matches!(
        reason,
        "nudity" | "malware" | "profanity" | "illegal" | "spam" | "impersonation" | "other"
    ) {
        return Err("invalid-report-reason");
    }
    let target = &c.message["target"];
    let key = text(&target["pubkey"]);
    let id = text(&target["id"]);
    let tags = match text(&target["type"]) {
        "pubkey" => {
            let pubkey = nip19::pubkey(key).ok_or("invalid-pubkey")?;
            vec![json!(["p", pubkey, reason])]
        }
        "event" if is_hex(id, 64) => {
            let author = if is_hex(key, 64) {
                key.to_owned()
            } else {
                let event = c.store.get(id).ok_or("author-unresolved")?;
                event["pubkey"]
                    .as_str()
                    .ok_or("author-unresolved")?
                    .to_owned()
            };
            vec![json!(["e", id, reason]), json!(["p", author])]
        }
        _ => return Err("invalid-target"),
    };
    Ok(result(&publish(
        c,
        state,
        1984,
        tags,
        text(&c.message["text"]),
    )))
}

pub(super) fn handle(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let user = text(&state["user"]);
    match c.route {
        "common.encodeNip19" => nip19::encode(&c.message["input"]),
        "common.decodeNip19" => nip19::decode(text(&c.message["value"])),
        "common.getProfile" => Ok(profile(c)),
        "common.follows" => Ok(follows(c, user)),
        _ if user.is_empty() => Err("not-signed-in"),
        "common.follow" | "common.unfollow" => change_follows(c, state),
        "common.react" => react(c, state),
        _ => report(c, state),
    }
}
