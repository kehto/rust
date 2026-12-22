//! The native equivalent of the NAP-INTENT convention URI binding.

use bech32::{Bech32, primitives::decode::CheckedHrpstring};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use serde_json::{Map, Value};

/// A recommendation for discovery. A handler choice takes precedence over this hint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IntentHandlerHint {
    /// Named applet coordinate, preserving the opaque identifier.
    pub address: String,
    /// Optional relay hints in the order supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relays: Option<Vec<String>>,
}

/// Normalized fields for an `intent.invoke` request, without a transport id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedIntentUri {
    /// The role before the slash.
    pub archetype: String,
    /// The operation after the slash.
    pub action: String,
    /// Stable queryless and fragment-free convention.
    pub convention: String,
    /// Decoded query fields or the caller's explicit JSON value, including null.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    /// Recommendation decoded from a fragment or provided in options.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handler_hint: Option<IntentHandlerHint>,
    /// Caller-selected catalog identifier or selection mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
    /// Optional focus and reuse hints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behavior: Option<Value>,
}

/// Why a convention URI could not be converted to an invocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct IntentUriError(&'static str);

type Parsed<T> = Result<T, IntentUriError>;

/// Normalize a NAP-INTENT invocation for use by a native host.
///
/// Values remain text. A plus sign is literal, and duplicate names are checked
/// after percent decoding. A query cannot be combined with `options.payload`,
/// nor can a fragment be combined with an explicit `handlerHint`.
///
/// ```
/// use kehto_shell::normalize_intent_uri;
/// let request = normalize_intent_uri("napplet:profile/open?q=a+b%20c", None)?;
/// assert_eq!(request.convention, "napplet:profile/open");
/// assert_eq!(request.payload.unwrap()["q"], "a+b c");
/// # Ok::<(), kehto_shell::IntentUriError>(())
/// ```
pub fn normalize_intent_uri(uri: &str, options: Option<&Value>) -> Parsed<NormalizedIntentUri> {
    let (path, fragment) = split(uri, '#');
    let (convention, query) = split(path, '?');
    let (archetype, action) = convention
        .strip_prefix("napplet:")
        .and_then(|path| path.split_once('/'))
        .ok_or(IntentUriError(
            "Intent URI must be napplet:<archetype>/<action>",
        ))?;
    if !slug(archetype) || !slug(action) {
        return Err(IntentUriError(
            "Intent URI archetype and action must be lowercase slugs",
        ));
    }
    let empty = Map::new();
    let options = match options {
        None => &empty,
        Some(value) => value
            .as_object()
            .ok_or(IntentUriError("Intent options must be an object"))?,
    };
    if options.keys().any(|key| {
        !matches!(
            key.as_str(),
            "handler" | "handlerHint" | "payload" | "behavior"
        )
    }) {
        return Err(IntentUriError("Intent options contain unsupported fields"));
    }
    let handler = options
        .get("handler")
        .map(|v| {
            text(v)
                .map(str::to_owned)
                .ok_or(IntentUriError("Intent handler must be non-empty text"))
        })
        .transpose()?;
    let behavior = options.get("behavior").map(parse_behavior).transpose()?;
    let payload = match (query, options.get("payload")) {
        (Some(_), Some(_)) => {
            return Err(IntentUriError(
                "Intent URI query cannot accompany options.payload",
            ));
        }
        (Some(""), None) => None,
        (Some(query), None) => Some(parse_query(query)?),
        (None, explicit) => explicit.cloned(),
    };
    let handler_hint = match (fragment, options.get("handlerHint")) {
        (Some(""), _) => return Err(IntentUriError("Intent URI fragment must be a bare naddr")),
        (Some(_), Some(_)) => {
            return Err(IntentUriError(
                "Intent URI fragment cannot accompany options.handlerHint",
            ));
        }
        (Some(fragment), None) => Some(decode_fragment(fragment)?),
        (None, hint) => hint.map(parse_hint).transpose()?,
    };
    Ok(NormalizedIntentUri {
        archetype: archetype.into(),
        action: action.into(),
        convention: convention.into(),
        payload,
        handler_hint,
        handler,
        behavior,
    })
}

fn split(input: &str, separator: char) -> (&str, Option<&str>) {
    input
        .split_once(separator)
        .map_or((input, None), |(left, right)| (left, Some(right)))
}

fn slug(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('-')
        && part
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.is_empty())
}

fn parse_behavior(value: &Value) -> Parsed<Value> {
    let fields = value
        .as_object()
        .ok_or(IntentUriError("Intent behavior must be an object"))?;
    if fields
        .iter()
        .any(|(key, value)| !matches!(key.as_str(), "focus" | "reuse") || !value.is_boolean())
    {
        return Err(IntentUriError(
            "Intent behavior contains unsupported fields",
        ));
    }
    Ok(value.clone())
}

fn decode(input: &str, error: &'static str) -> Parsed<String> {
    // percent_decode_str preserves stray '%' sequences. The binding must reject them.
    for (offset, _) in input.match_indices('%') {
        if !input
            .as_bytes()
            .get(offset + 1..offset + 3)
            .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
        {
            return Err(IntentUriError(error));
        }
    }
    percent_decode_str(input)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| IntentUriError(error))
}

fn parse_query(query: &str) -> Parsed<Value> {
    let mut fields = Map::new();
    for field in query.split('&') {
        let (key, value) = field
            .split_once('=')
            .filter(|(k, v)| !k.is_empty() && !v.contains('='))
            .ok_or(IntentUriError("Intent URI query fields must be name=value"))?;
        let key = decode(
            key,
            "Intent URI has malformed percent-encoding in a query name",
        )?;
        let value = decode(
            value,
            "Intent URI has malformed percent-encoding in a query value",
        )?;
        if fields.insert(key, Value::String(value)).is_some() {
            return Err(IntentUriError(
                "Intent URI query names must be unique after decoding",
            ));
        }
    }
    Ok(Value::Object(fields))
}

fn parse_hint(value: &Value) -> Parsed<IntentHandlerHint> {
    let fields = value
        .as_object()
        .ok_or(IntentUriError("Intent handlerHint must be an object"))?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "address" | "relays"))
    {
        return Err(IntentUriError(
            "Intent handlerHint contains unsupported fields",
        ));
    }
    let address = fields
        .get("address")
        .and_then(text)
        .filter(|address| {
            address
                .strip_prefix("35129:")
                .and_then(|s| s.split_once(':'))
                .is_some_and(|(key, id)| {
                    !id.is_empty()
                        && key.len() == 64
                        && key
                            .bytes()
                            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
                })
        })
        .ok_or(IntentUriError(
            "Intent handlerHint address must be a named 35129 coordinate",
        ))?;
    let relays = fields
        .get("relays")
        .map(|value| {
            value
                .as_array()
                .and_then(|items| items.iter().map(|r| text(r).map(str::to_owned)).collect())
                .ok_or(IntentUriError(
                    "Intent handlerHint relays must be non-empty text",
                ))
        })
        .transpose()?;
    Ok(IntentHandlerHint {
        address: address.into(),
        relays,
    })
}

fn decode_fragment(fragment: &str) -> Parsed<IntentHandlerHint> {
    const INVALID: IntentUriError = IntentUriError("Intent URI fragment is not a valid naddr");
    if !fragment.starts_with("naddr1") || fragment.bytes().any(|c| c.is_ascii_uppercase()) {
        return Err(IntentUriError(
            "Intent URI fragment must be a bare lowercase naddr",
        ));
    }
    let decoded = CheckedHrpstring::new::<Bech32>(fragment).map_err(|_| INVALID)?;
    let bytes: Vec<u8> = decoded.byte_iter().collect();
    // Reject non-canonical padding, including unused trailing bits.
    if decoded.hrp().as_str() != "naddr"
        || bech32::encode::<Bech32>(decoded.hrp(), &bytes).as_deref() != Ok(fragment)
    {
        return Err(INVALID);
    }
    let mut input = bytes.as_slice();
    let mut id = None;
    let mut key = None;
    let mut kind = None;
    let mut relays = Vec::new();
    while !input.is_empty() {
        let [tag, length, rest @ ..] = input else {
            return Err(INVALID);
        };
        let (bytes, next) = rest.split_at_checked(*length as usize).ok_or(INVALID)?;
        input = next;
        let utf8 = || {
            std::str::from_utf8(bytes)
                .map_err(|_| IntentUriError("Intent URI fragment contains invalid UTF-8"))
        };
        match *tag {
            0 if id.is_none() => id = Some(utf8()?),
            0 => return Err(IntentUriError("Intent URI fragment repeats its identifier")),
            1 if !bytes.is_empty() => relays.push(utf8()?.to_owned()),
            1 => {
                return Err(IntentUriError(
                    "Intent URI fragment has an empty relay hint",
                ));
            }
            2 if key.is_none() && bytes.len() == 32 => key = Some(hex::encode(bytes)),
            2 => return Err(IntentUriError("Intent URI fragment has an invalid pubkey")),
            3 if kind.is_none() && bytes.len() == 4 => kind = Some(bytes),
            3 => return Err(IntentUriError("Intent URI fragment has an invalid kind")),
            _ => {
                return Err(IntentUriError(
                    "Intent URI fragment has unsupported naddr data",
                ));
            }
        }
    }
    match (kind, key, id) {
        (Some(kind), Some(key), Some(id)) if kind == 35129u32.to_be_bytes() && !id.is_empty() => {
            Ok(IntentHandlerHint {
                address: format!("35129:{key}:{id}"),
                relays: (!relays.is_empty()).then_some(relays),
            })
        }
        _ => Err(IntentUriError(
            "Intent URI fragment must recommend a named 35129 napplet",
        )),
    }
}
