//! Public NIP-19 identifiers for NAP-COMMON draft 8cd0eae. The mock writes
//! TLVs in ascending order to match the byte strings produced by kehto/web.

use crate::{
    domains::{decode_bech32, encode_bech32, parse_tlv},
    is_hex,
    store::{strings, text},
};
use serde_json::{Value, json};

const INVALID: &str = "invalid-nip19";
const BAD_KEY: &str = "invalid-pubkey";
const UNSUPPORTED: &str = "unsupported-nip19-type";
const MAX_LENGTH: usize = 5000;

fn hex_bytes(input: &Value, error: &'static str) -> Result<Vec<u8>, &'static str> {
    let candidate = text(input);
    if !is_hex(candidate, 64) {
        return Err(error);
    }
    Ok(hex::decode(candidate).expect("validated hexadecimal"))
}

// Reject overflowing fields before writing a length byte. A truncated
// length would change the meaning of the following TLVs.
fn append(data: &mut Vec<u8>, tag: u8, value: &[u8]) -> Result<(), &'static str> {
    let length = u8::try_from(value.len()).map_err(|_| INVALID)?;
    if data.len() > MAX_LENGTH {
        return Err(INVALID);
    }
    data.extend([tag, length]);
    data.extend(value);
    Ok(())
}

fn pointer(prefix: &str, input: &Value) -> Result<Vec<u8>, &'static str> {
    let kind = input["kind"].as_u64().and_then(|v| u32::try_from(v).ok());
    let special = match prefix {
        "nrelay" => input["relay"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(INVALID)?
            .as_bytes()
            .to_vec(),
        "nprofile" => hex_bytes(&input["pubkey"], BAD_KEY)?,
        "nevent" => hex_bytes(&input["eventId"], INVALID)?,
        "naddr" if kind.is_some() => input["identifier"]
            .as_str()
            .ok_or(INVALID)?
            .as_bytes()
            .to_vec(),
        _ => return Err(INVALID),
    };
    let mut data = Vec::new();
    append(&mut data, 0, &special)?;
    if prefix == "nrelay" {
        return Ok(data);
    }
    for relay in strings(&input["relays"]) {
        append(&mut data, 1, relay.as_bytes())?;
    }
    if prefix != "nprofile" {
        let author = if prefix == "naddr" {
            Some(&input["pubkey"])
        } else {
            input.get("author")
        };
        if let Some(key) = author {
            append(&mut data, 2, &hex_bytes(key, BAD_KEY)?)?;
        }
        if let Some(kind) = kind {
            append(&mut data, 3, &kind.to_be_bytes())?;
        }
    }
    Ok(data)
}

pub(super) fn encode(input: &Value) -> Result<Value, &'static str> {
    if !input.is_object() {
        return Err(INVALID);
    }
    let prefix = text(&input["type"]);
    let bytes = match prefix {
        "npub" => hex_bytes(&input["hex"], BAD_KEY)?,
        "note" => hex_bytes(&input["hex"], INVALID)?,
        "nrelay" | "nprofile" | "nevent" | "naddr" => pointer(prefix, input)?,
        _ => return Err(UNSUPPORTED),
    };
    let value = encode_bech32(prefix, &bytes).ok_or(INVALID)?;
    Ok(json!({"ok":true,"nip19Type":prefix,"value":value}))
}

fn decode_pointer(prefix: &str, bytes: &[u8]) -> Result<Value, &'static str> {
    let fields = parse_tlv(bytes);
    // Hashtree tolerates truncated trailing data. The COMMON mock requires
    // complete records and ignores unknown tags only after checking lengths.
    let consumed: usize = fields.values().flatten().map(|value| value.len() + 2).sum();
    if bytes.len() != consumed {
        return Err(INVALID);
    }
    let first = |tag| fields.get(&tag)?.first().copied();
    let special = first(0).ok_or(INVALID)?;
    let author = first(2).filter(|bytes| bytes.len() == 32).map(hex::encode);
    let kind = first(3)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_be_bytes);
    let mut output = json!({"ok":true,"nip19Type":prefix});
    match prefix {
        "nrelay" => {
            output["relay"] = json!(String::from_utf8_lossy(special));
            return Ok(output);
        }
        "nprofile" if special.len() == 32 => output["pubkey"] = json!(hex::encode(special)),
        "nevent" if special.len() == 32 => {
            output["eventId"] = json!(hex::encode(special));
            if let Some(author) = author {
                output["author"] = json!(author);
            }
            if let Some(kind) = kind {
                output["kind"] = json!(kind);
            }
        }
        "naddr" => {
            output["identifier"] = json!(String::from_utf8_lossy(special));
            output["pubkey"] = json!(author.ok_or(INVALID)?);
            output["kind"] = json!(kind.ok_or(INVALID)?);
        }
        _ => return Err(INVALID),
    }
    if let Some(relays) = fields.get(&1) {
        output["relays"] = json!(
            relays
                .iter()
                .map(|v| String::from_utf8_lossy(v))
                .collect::<Vec<_>>()
        );
    }
    Ok(output)
}

pub(super) fn decode(value: &str) -> Result<Value, &'static str> {
    if value.is_empty() || value.len() > MAX_LENGTH {
        return Err(INVALID);
    }
    if value
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("nsec1"))
    {
        return Err(UNSUPPORTED);
    }
    let (prefix, bytes) = decode_bech32(value).ok_or(INVALID)?;
    match prefix.as_str() {
        "npub" | "note" if bytes.len() == 32 => {
            Ok(json!({"ok":true,"nip19Type":prefix,"hex":hex::encode(bytes)}))
        }
        "npub" | "note" => Err(INVALID),
        "nrelay" | "nprofile" | "nevent" | "naddr" => decode_pointer(&prefix, &bytes),
        _ => Err(UNSUPPORTED),
    }
}

pub(super) fn npub(value: &str) -> Option<String> {
    if !value.get(..5)?.eq_ignore_ascii_case("npub1") {
        return None;
    }
    decode(value).ok()?["hex"].as_str().map(str::to_owned)
}

pub(super) fn pubkey(value: &str) -> Option<String> {
    if is_hex(value, 64) {
        Some(value.to_owned())
    } else {
        npub(value)
    }
}
