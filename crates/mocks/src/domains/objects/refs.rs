//! Logical identifiers for the Hashtree and resource fixtures.

use crate::{
    is_hex,
    store::{items, text},
};
use bech32::{Bech32, Checksum, Hrp, primitives::decode::CheckedHrpstring};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use std::collections::BTreeMap;

// NAP-COMMON and nostr-tools support identifiers up to 5,000 characters.
// Use the Bech32 checksum unchanged with the NIP-19 length bound.
enum Nip19Checksum {}

impl Checksum for Nip19Checksum {
    type MidstateRepr = u32;
    const CODE_LENGTH: usize = 5_000;
    const CHECKSUM_LENGTH: usize = Bech32::CHECKSUM_LENGTH;
    const GENERATOR_SH: [u32; 5] = Bech32::GENERATOR_SH;
    const TARGET_RESIDUE: u32 = Bech32::TARGET_RESIDUE;
}

pub(crate) fn encode_bech32(prefix: &str, bytes: &[u8]) -> Option<String> {
    bech32::encode::<Nip19Checksum>(Hrp::parse(prefix).ok()?, bytes).ok()
}

pub(crate) fn decode_bech32(value: &str) -> Option<(String, Vec<u8>)> {
    let checked = CheckedHrpstring::new::<Nip19Checksum>(value).ok()?;
    checked.validate_segwit_padding().ok()?;
    Some((checked.hrp().to_lowercase(), checked.byte_iter().collect()))
}

pub(crate) fn parse_tlv(mut bytes: &[u8]) -> BTreeMap<u8, Vec<&[u8]>> {
    let mut result = BTreeMap::new();
    while let [tag, length, rest @ ..] = bytes {
        let Some((value, tail)) = rest.split_at_checked(usize::from(*length)) else {
            break;
        };
        result.entry(*tag).or_insert_with(Vec::new).push(value);
        bytes = tail;
    }
    result
}

pub(crate) fn decode_nhash(value: &str) -> Option<Value> {
    let (prefix, payload) = decode_bech32(value)?;
    if prefix != "nhash" {
        return None;
    }
    let records = parse_tlv(&payload);
    let digest = |tag| {
        records
            .get(&tag)?
            .first()
            .filter(|v| v.len() == 32)
            .map(hex::encode)
    };
    let mut cid = json!({"hash": digest(0)?});
    if let Some(key) = digest(1) {
        cid["key"] = key.into();
    }
    Some(cid)
}

pub(super) fn cid(hash: &str, key: Option<&str>) -> Option<Value> {
    if !is_hex(hash, 64) || key.is_some_and(|k| !is_hex(k, 64)) {
        return None;
    }
    let mut bytes = vec![0, 32];
    bytes.extend(hex::decode(hash).ok()?);
    let mut value = json!({"hash": hash});
    if let Some(key) = key {
        bytes.extend([1, 32]);
        bytes.extend(hex::decode(key).ok()?);
        value["key"] = key.into();
    }
    value["nhash"] = encode_bech32("nhash", &bytes)?.into();
    Some(value)
}

pub(crate) fn identifier_to_pubkey(identifier: &str) -> Option<String> {
    if is_hex(identifier, 64) {
        return Some(identifier.to_owned());
    }
    let (prefix, bytes) = decode_bech32(identifier)?;
    (prefix == "npub" && bytes.len() == 32).then(|| hex::encode(bytes))
}

pub(crate) fn walk_hashtree<'a>(
    nodes: &'a Value,
    root_hash: &str,
    segments: &[&str],
) -> Option<&'a Value> {
    let mut current = nodes.get(root_hash)?;
    for segment in segments {
        let entry = items(&current["entries"])
            .iter()
            .find(|e| e["name"] == *segment)?;
        current = nodes.get(text(&entry["hash"]))?;
    }
    Some(current)
}

pub(crate) struct HtreeUrl {
    pub identifier: String,
    pub tree_name: String,
    pub entry_path: String,
    pub fragment: String,
}

pub(super) fn valid_path(path: &str) -> bool {
    !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn decode_segment(segment: &str) -> Option<String> {
    // The URL crate intentionally accepts malformed percent escapes. Match
    // decodeURIComponent and reject those before looking up an object.
    if segment.split('%').skip(1).any(|s| {
        !s.get(..2)
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
    }) {
        return None;
    }
    let value = percent_decode_str(segment).decode_utf8().ok()?;
    valid_path(&value).then(|| value.into_owned())
}

pub(crate) fn parse_htree_url(url: &str) -> Option<HtreeUrl> {
    let rest = url.strip_prefix("htree://")?;
    let (body, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    if body.contains('?') {
        return None;
    }
    let mut segments = body.split('/').map(decode_segment);
    let identifier = segments.next()??;
    // HTS-01 treats an encoded slash in the tree name as part of one name.
    let tree_name = segments.next()??;
    let entries = segments.collect::<Option<Vec<_>>>()?;
    if identifier.contains('/') || entries.iter().any(|entry| entry.contains('/')) {
        return None;
    }
    Some(HtreeUrl {
        identifier,
        tree_name,
        entry_path: entries.join("/"),
        fragment: fragment.to_owned(),
    })
}

/// Parse a Hashtree reference without looking up any bytes or mutable root.
///
/// Accepts an nhash (including its `hashtree:` URI), a hexadecimal hash
/// with an optional key, an `htree://` URL or an npub and logical path.
/// Returns the wire object for `hashtree.parseRef`, or `None` on invalid input.
///
/// ```
/// use kehto_mocks::parse_hashtree_ref;
/// let reference = parse_hashtree_ref("htree://alice/docs%2F2026/index.md").unwrap();
/// assert_eq!(reference["treePath"], "docs/2026");
/// assert_eq!(reference["entryPath"], "index.md");
/// ```
pub fn parse_hashtree_ref(reference: &str) -> Option<Value> {
    let nhash = reference.strip_prefix("hashtree:").unwrap_or(reference);
    if nhash.starts_with("nhash1") {
        let mut cid = decode_nhash(nhash)?;
        cid["nhash"] = nhash.into();
        return Some(json!({"kind":"nhash","ref":reference,"cid":cid}));
    }
    if reference.starts_with("htree://") {
        let url = parse_htree_url(reference)?;
        let mut result = json!({"kind":"htree","ref":reference,"identifier":url.identifier,
            "treePath":url.tree_name,"entryPath":url.entry_path});
        match url.fragment.as_str() {
            "" => {}
            "private" => result["visibility"] = "private".into(),
            fragment => {
                let secret = fragment.strip_prefix("k=").filter(|key| is_hex(key, 64))?;
                result["visibility"] = "link-visible".into();
                result["shareSecret"] = secret.into();
            }
        }
        return Some(result);
    }
    if reference.starts_with("npub1") {
        let (identifier, path) = reference.split_once('/')?;
        identifier_to_pubkey(identifier)?;
        if !valid_path(path) {
            return None;
        }
        let (tree, entry) = path.split_once('/').unwrap_or((path, ""));
        return Some(
            json!({"kind":"npub-path","ref":reference,"identifier":identifier,
            "treePath":tree,"entryPath":entry}),
        );
    }
    let (hash, key) = reference
        .split_once(':')
        .map_or((reference, None), |(h, k)| (h, Some(k)));
    Some(json!({"kind":"cid","ref":reference,"cid":cid(hash, key)?}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bech32_checksum_does_not_replace_type_and_length_checks() {
        let bytes = [0; 32];
        let npub = encode_bech32("npub", &bytes).unwrap();
        assert_eq!(decode_nhash(&npub), None);
        let short = encode_bech32("nhash", &[0, 1, 0]).unwrap();
        assert_eq!(decode_nhash(&short), None);
        let hash = hex::encode(bytes);
        let secret = hex::encode([1; 32]);
        for key in [None, Some(secret.as_str())] {
            let encoded = cid(&hash, key).unwrap();
            let decoded = decode_nhash(encoded["nhash"].as_str().unwrap()).unwrap();
            assert_eq!(decoded["hash"], hash);
            assert_eq!(decoded["key"].as_str(), key);
        }
        assert!(parse_tlv(&[0, 32, 1]).is_empty());
        assert_eq!(parse_tlv(&[0, 1, 1, 2, 4, 0])[&0], vec![&[1]]);
    }
}
