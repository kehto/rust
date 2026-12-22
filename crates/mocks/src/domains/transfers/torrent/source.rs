//! The web catalog contains synthetic v1 identities. Metainfo and image
//! bytes are deterministic fixture data, never proofs of torrent integrity.
use super::{caps, uint};
use crate::{create_seeded_rng, decode_base64, hash_label, is_hex, store::text};
use serde_json::{Value, json};
use url::form_urlencoded;

/// Default tracker name in the catalog. No network request is made.
pub const DEFAULT_TRACKER: &str = "udp://tracker.example.org:6969/announce";
const PIECE_LENGTH: u64 = 4 * 1024 * 1024;

/// Size in bytes of an exported metainfo buffer.
pub fn binary_length(binary: &[u8]) -> usize {
    binary.len()
}

fn string(value: &str) -> String {
    format!("{}:{value}", value.len())
}

fn info(image: &Value) -> Vec<u8> {
    let size = uint(&image["sizeBytes"]);
    let mut rng = create_seeded_rng(hash_label(&format!("pieces:{}", text(&image["id"]))));
    let len = size.div_ceil(PIECE_LENGTH) * 20;
    // The web fixture counts the UTF-8 bytes of its binary JS string in
    // the prefix, then base64-encodes the original single-byte values.
    let pieces = (0..len).map(|_| rng.int(256) as u8).collect::<Vec<_>>();
    let prefix_len = pieces.len() + pieces.iter().filter(|b| **b >= 128).count();
    let name = string(text(&image["fileName"]));
    let mut bytes = format!(
        "4:infod6:lengthi{size}e4:name{name}12:piece lengthi{PIECE_LENGTH}e6:pieces{prefix_len}:"
    )
    .into_bytes();
    bytes.extend(pieces);
    bytes.extend(b"ee");
    bytes
}

/// Build the web mock's binary metainfo for one catalog image and tracker list.
/// Synthetic piece data and catalog identifiers are for test scenarios only.
///
/// ```
/// use kehto_mocks::{linux_distros, mock_metainfo, parse_torrent_source, encode_base64};
/// use serde_json::json;
///
/// let images = linux_distros();
/// let data = mock_metainfo(&images[0], &[]);
/// let source = json!({"sourceType":"metainfo","metainfo":encode_base64(&data)});
/// assert_eq!(parse_torrent_source(&source, images)["claimedV1"], images[0]["infoHash"]);
/// ```
pub fn mock_metainfo(image: &Value, trackers: &[&str]) -> Vec<u8> {
    let announce = string(trackers.first().copied().unwrap_or(DEFAULT_TRACKER));
    let mut header = format!("d8:announce{announce}13:announce-listl");
    for tracker in trackers {
        header.push('l');
        header.push_str(&string(tracker));
        header.push('e');
    }
    header.push_str("e10:created by11:kehto-mocks");
    let mut binary = header.into_bytes();
    binary.extend(info(image));
    binary
}

fn magnet(input: &Value) -> Result<String, &'static str> {
    let raw = text(input);
    let invalid = "invalid-magnet";
    let query = raw.strip_prefix("magnet:?").ok_or(invalid)?;
    let parameters = query.split('#').next().expect("query");
    let mut matched = None;
    for (_, value) in form_urlencoded::parse(parameters.as_bytes()).filter(|(k, _)| k == "xt") {
        let value = value.to_ascii_lowercase();
        if value.starts_with("urn:btmh:") {
            return Err("unsupported-format");
        }
        let Some(id) = value.strip_prefix("urn:btih:") else {
            continue;
        };
        if !is_hex(id, 40) {
            return Err(invalid);
        }
        if matched.as_deref().is_some_and(|known| known != id) {
            return Err("hash-mismatch");
        }
        matched = Some(id.to_owned());
    }
    matched.ok_or(invalid)
}

fn hashes(input: &Value) -> Result<String, &'static str> {
    let v1 = input.get("v1");
    let v2 = input.get("v2");
    if (v1.is_none() && v2.is_none())
        || v1.is_some_and(|v| !is_hex(text(v), 40))
        || v2.is_some_and(|v| !is_hex(text(v), 64))
    {
        return Err("invalid-infohash");
    }
    // A v2 identity cannot be verified against these v1-only images.
    if v2.is_some() {
        return Err("unsupported-format");
    }
    Ok(text(&input["v1"]).to_owned())
}

fn metainfo(input: &Value, catalog: &[Value]) -> Result<String, &'static str> {
    let max = uint(&caps()["maxMetainfoBytes"]) as usize;
    let input = text(input);
    if input.len() > max.div_ceil(3) * 4 {
        return Err("too-large");
    }
    let bytes = decode_base64(input).ok_or("invalid-source")?;
    if bytes.len() > max {
        return Err("too-large");
    }
    // A matching filename alone cannot identify a valid round trip.
    if !bytes.starts_with(b"d8:announce") {
        return Err("invalid-source");
    }
    catalog
        .iter()
        .find(|image| bytes.ends_with(&info(image)))
        .map(|image| text(&image["infoHash"]).to_owned())
        .ok_or("invalid-source")
}

fn parse(raw: &Value, catalog: &[Value]) -> Result<Value, &'static str> {
    if !raw.is_object() {
        return Err("invalid-source");
    }
    let kind = text(&raw["sourceType"]);
    let required = match kind {
        "magnet" => "magnet",
        "infohash" => "hashes",
        "metainfo" => "metainfo",
        "runtime-file-set" => "runtimeFileSetId",
        _ => return Err("unsupported-source"),
    };
    for key in ["magnet", "hashes", "metainfo", "runtimeFileSetId"] {
        if raw.get(key).is_some() != (key == required) {
            return Err("invalid-source");
        }
    }
    let input = &raw[required];
    let hash = match kind {
        "magnet" => magnet(input)?,
        "infohash" => hashes(input)?,
        "metainfo" => metainfo(input, catalog)?,
        _ => {
            let handle = input.as_str().ok_or("invalid-source")?;
            return Ok(json!({"ok":true,"sourceType":kind,"runtimeFileSetId":handle}));
        }
    };
    let mut result = json!({"ok":true,"sourceType":kind,"claimedV1":hash});
    if let Some(image) = catalog.iter().find(|image| image["infoHash"] == hash) {
        result["image"] = image.clone();
    }
    Ok(result)
}

/// Resolve a source against a test catalog. A valid unknown hash is accepted
/// without an image so a later simulation step can produce a no-peers error.
pub fn parse_torrent_source(raw: &Value, catalog: &[Value]) -> Value {
    match parse(raw, catalog) {
        Ok(parsed) => parsed,
        Err(error) => json!({"ok":false,"error":error}),
    }
}
