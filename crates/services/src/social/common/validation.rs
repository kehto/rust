use super::super::{
    CommonNip19EncodeInput::{Nprofile, Npub},
    decode_nip19, lower_hex,
};
use super::{CommonProfileTarget, CommonReportTarget, CommonResult};
use indexmap::IndexSet;
use serde_json::Value;
use url::Url;

pub(super) fn profile(value: &str) -> CommonResult<CommonProfileTarget> {
    let (pubkey, relays) = if lower_hex(value) {
        (value.to_string(), Vec::new())
    } else {
        match decode_nip19(value) {
            Ok(Npub { hex }) => (hex, Vec::new()),
            Ok(Nprofile { pubkey, relays }) => (pubkey, relays),
            _ => return Err("invalid-profile-target"),
        }
    };
    Ok(CommonProfileTarget { pubkey, relays })
}

pub(super) fn decode_pubkeys(keys: &[String]) -> CommonResult<IndexSet<String>> {
    if keys.is_empty() {
        return Err("invalid-pubkey");
    }
    keys.iter()
        .map(|key| match decode_nip19(key) {
            Ok(Npub { hex }) => Ok(hex),
            _ => Err("invalid-pubkey"),
        })
        .collect()
}

/// Apply a NIP-02 follow or unfollow to the current kind 3 tags.
/// Preserve existing relay hints, petnames, unrelated tags and their order.
/// The caller keeps the event content and signs the replacement.
///
/// ```
/// use kehto_services::{merge_follows, CommonNip19EncodeInput, encode_nip19};
/// let hex = "ab".repeat(32);
/// let key = encode_nip19(&CommonNip19EncodeInput::Npub { hex: hex.clone() })?;
/// let tags = merge_follows(&[], &[key], true)?;
/// assert_eq!(tags[0], ["p", hex.as_str()]);
/// # Ok::<(), &'static str>(())
/// ```
pub fn merge_follows(
    current: &[Vec<String>],
    npubs: &[String],
    follow: bool,
) -> CommonResult<Vec<Vec<String>>> {
    let mut keys = decode_pubkeys(npubs)?;
    let mut result = Vec::new();
    for tag in current {
        if let [kind, key, ..] = tag.as_slice()
            && kind == "p"
        {
            if follow {
                keys.shift_remove(key);
            } else if keys.contains(key) {
                continue;
            }
        }
        result.push(tag.clone());
    }
    if follow {
        result.extend(keys.into_iter().map(|key| vec!["p".into(), key]));
    }
    Ok(result)
}

pub(super) fn report_resource(target: &CommonReportTarget) -> CommonResult<&str> {
    match target {
        CommonReportTarget::Event { id, pubkey, .. }
            if lower_hex(id) && pubkey.as_deref().is_none_or(lower_hex) =>
        {
            Ok(id)
        }
        CommonReportTarget::Pubkey { pubkey, .. }
            if lower_hex(pubkey) || matches!(decode_nip19(pubkey), Ok(Npub { .. })) =>
        {
            Ok(pubkey)
        }
        _ => Err("invalid-target"),
    }
}

pub(super) fn reaction(input: &Value) -> CommonResult<(&str, &str, Option<&str>)> {
    let event_id = input["targetEventId"]
        .as_str()
        .filter(|s| lower_hex(s))
        .ok_or("invalid-target")?;
    let reaction = input["reaction"].as_str().ok_or("invalid-reaction")?;
    let href = match input.get("customEmojiHref") {
        None if matches!(reaction, "+" | "-") || emojis::get(reaction).is_some() => None,
        Some(Value::String(href)) if shortcode(reaction) && valid_emoji_url(href) => {
            Some(href.as_str())
        }
        _ => return Err("invalid-reaction"),
    };
    Ok((event_id, reaction, href))
}

fn shortcode(reaction: &str) -> bool {
    reaction
        .strip_prefix(':')
        .and_then(|code| code.strip_suffix(':'))
        .is_some_and(|code| {
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn valid_emoji_url(href: &str) -> bool {
    Url::parse(href).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    })
}
