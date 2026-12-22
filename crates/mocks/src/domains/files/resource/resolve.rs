//! Offline scheme dispatch uses the same fixed image and event snapshots as
//! the web mocks. Test content IDs are labels, never integrity assertions.

use super::{Resolution, ResolvedResource, failure};
use crate::{
    MOCK_STORE_EVENTS, decode_base64,
    domains::{
        INITIAL, decode_bech32, decode_nhash, identifier_to_pubkey, parse_htree_url, parse_tlv,
        walk_hashtree,
    },
    find_linux_distro, find_mock_account, is_hex, linux_distros, placeholder_bytes, sniff_mime,
    store::{strings, text},
};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use serde_json::Value;
use std::net::Ipv4Addr;
use url::{Host, Url};

fn resource(bytes: Vec<u8>, mime: &str) -> ResolvedResource {
    ResolvedResource {
        bytes,
        mime: mime.into(),
    }
}

fn png(label: &str) -> ResolvedResource {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend(placeholder_bytes(label, 248));
    resource(bytes, "image/png")
}

fn classify(bytes: Vec<u8>, fallback: &str) -> ResolvedResource {
    match sniff_mime(&bytes) {
        kind if kind == "image/svg+xml" || fallback == "image/svg+xml" => png(&format!(
            "raster:{}",
            hex::encode(&bytes[..bytes.len().min(16)])
        )),
        "application/octet-stream"
            if fallback == "text/plain" && std::str::from_utf8(&bytes).is_ok() =>
        {
            resource(bytes, "text/plain")
        }
        "application/octet-stream"
            if fallback == "application/json"
                && serde_json::from_slice::<Value>(&bytes).is_ok() =>
        {
            resource(bytes, "application/json")
        }
        mime => resource(bytes, mime),
    }
}

fn private_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
}

fn blocked(host: Host<&str>) -> bool {
    match host {
        Host::Domain(host) => {
            let host = host.trim_end_matches('.');
            host == "localhost" || host.ends_with(".localhost")
        }
        Host::Ipv4(ip) => private_v4(ip),
        Host::Ipv6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
                || ip.to_ipv4_mapped().is_some_and(private_v4)
        }
    }
}

pub(super) fn https(url: &str, opts: &Value) -> Resolution {
    let parsed =
        Url::parse(url).map_err(|_| failure("invalid-request", format!("invalid URL: {url}")))?;
    if parsed.host().is_none_or(blocked)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(failure(
            "blocked-by-policy",
            format!(
                "private host {} is blocked",
                parsed.host_str().unwrap_or_default()
            ),
        ));
    }
    if let Some(extra) = opts["resources"].get(url) {
        let data = super::super::payload(&extra["bytes"])
            .ok_or_else(|| failure("decode-failed", "invalid resource bytes"))?;
        let mime = extra["mime"].as_str().unwrap_or("application/octet-stream");
        return Ok(classify(data, mime));
    }
    if let Some(image) = linux_distros()
        .iter()
        .find(|image| strings(&image["mirrors"]).any(|s| s == url))
    {
        return catalog(image);
    }
    if let Some(name) = parsed
        .path()
        .strip_prefix('/')
        .and_then(|path| path.strip_suffix(".png"))
        && let Some(account) = find_mock_account(name)
        && let Some(profile) = MOCK_STORE_EVENTS
            .iter()
            .find(|e| e["kind"] == 0 && e["pubkey"] == account["pubkey"])
        && serde_json::from_str::<Value>(text(&profile["content"])).expect("fixture profile JSON")["picture"]
            == url
    {
        return Ok(png(&format!("avatar:{name}")));
    }
    Err(failure("not-found", format!("no mock resource at {url}")))
}

pub(super) fn data(rest: &str, max: u64) -> Resolution {
    let (header, payload) = rest
        .split_once(',')
        .ok_or_else(|| failure("invalid-request", "data URL has no payload"))?;
    let encoded = header.strip_suffix(";base64");
    let declared = encoded
        .unwrap_or(header)
        .split(';')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("text/plain");
    let bytes = if encoded.is_some() {
        decode_base64(payload)
    } else {
        let valid = payload.split('%').skip(1).all(|p| {
            p.get(..2)
                .is_some_and(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
        });
        valid
            .then(|| {
                percent_decode_str(payload)
                    .decode_utf8()
                    .ok()
                    .map(|s| s.into_owned().into_bytes())
            })
            .flatten()
    }
    .ok_or_else(|| failure("decode-failed", "data URL payload is not canonical"))?;
    if bytes.len() as u64 > max {
        return Err(failure(
            "too-large",
            format!("data URL exceeds {max} bytes"),
        ));
    }
    Ok(classify(bytes, declared))
}

fn catalog(image: &Value) -> Resolution {
    file(&INITIAL["hashtree"]["nodes"][text(&image["sha256"])])
}

fn file(node: &Value) -> Resolution {
    if node["type"] == "dir" {
        return Err(failure(
            "invalid-request",
            "directories do not yield file bytes",
        ));
    }
    let bytes = decode_base64(text(&node["bytes"])).expect("bundled file bytes");
    Ok(resource(bytes, text(&node["mime"])))
}

pub(super) fn blossom(rest: &str) -> Resolution {
    let path = rest
        .split('?')
        .next()
        .expect("split produces first segment");
    let hash = super::super::blob_hash(path).ok_or_else(|| {
        failure(
            "invalid-request",
            "blossom URI must be blossom:<sha256>.<ext>",
        )
    })?;
    let image = find_linux_distro(hash)
        .ok_or_else(|| failure("not-found", format!("no blob with hash {hash}")))?;
    catalog(image)
}

pub(super) fn immutable(nhash: &str) -> Resolution {
    let cid = decode_nhash(nhash)
        .ok_or_else(|| failure("invalid-request", "nhash failed bech32 or TLV validation"))?;
    let hash = text(&cid["hash"]);
    let node = INITIAL["hashtree"]["nodes"]
        .get(hash)
        .ok_or_else(|| failure("not-found", format!("no hashtree object {hash}")))?;
    if cid.get("key").is_some() {
        return Err(failure("decode-failed", "fixture object is unencrypted"));
    }
    file(node)
}

pub(super) fn htree(url: &str) -> Resolution {
    let parts =
        parse_htree_url(url).ok_or_else(|| failure("invalid-request", "malformed htree URL"))?;
    match parts.fragment.as_str() {
        "link-visible" => return Err(failure("invalid-request", "#link-visible is creation-only")),
        "private" => {
            return Err(failure(
                "blocked-by-policy",
                "private roots need authorization",
            ));
        }
        "" => {}
        fragment
            if fragment
                .strip_prefix("k=")
                .is_some_and(|key| is_hex(key, 64)) =>
        {
            return Err(failure("decode-failed", "fixture root is unencrypted"));
        }
        _ => return Err(failure("invalid-request", "unknown fragment")),
    }
    let pubkey = identifier_to_pubkey(&parts.identifier).ok_or_else(|| {
        failure(
            "invalid-request",
            "identifier must be an npub or 64-hex pubkey",
        )
    })?;
    let name = parts.tree_name;
    let tree = &INITIAL["hashtree"];
    let root = tree["roots"]
        .get(format!("{pubkey}/{name}"))
        .ok_or_else(|| failure("not-found", format!("no root {name} for {pubkey}")))?;
    let path = parts.entry_path;
    let segments: Vec<_> = path.split('/').filter(|s| !s.is_empty()).collect();
    let node = walk_hashtree(&tree["nodes"], text(&root["cid"]["hash"]), &segments)
        .ok_or_else(|| failure("not-found", format!("no entry {path}")))?;
    file(node)
}

// Keep the fixture's original field order. The JSON string itself is the
// returned byte sequence, so serializing an alphabetically sorted map differs.
#[derive(Serialize)]
struct WireEvent<'a> {
    id: &'a Value,
    pubkey: &'a Value,
    created_at: &'a Value,
    kind: &'a Value,
    tags: &'a Value,
    content: &'a Value,
    sig: &'a Value,
}

pub(super) fn nostr(reference: &str) -> Resolution {
    let (prefix, bytes) = decode_bech32(reference)
        .ok_or_else(|| failure("invalid-request", "nostr URI is not valid bech32"))?;
    let value = match prefix.as_str() {
        "note" | "npub" if bytes.len() == 32 => hex::encode(bytes),
        "nevent" | "nprofile" => {
            let tlv = parse_tlv(&bytes);
            let special = tlv
                .get(&0)
                .and_then(|values| values.first())
                .filter(|s| s.len() == 32)
                .ok_or_else(|| failure("invalid-request", "TLV special field missing"))?;
            hex::encode(special)
        }
        _ => {
            return Err(failure(
                "not-found",
                format!("unsupported NIP-19 prefix {prefix}"),
            ));
        }
    };
    let profile = matches!(prefix.as_str(), "npub" | "nprofile");
    let event = MOCK_STORE_EVENTS
        .iter()
        .filter(|e| matches!(e["kind"].as_u64(), Some(0 | 1 | 3 | 10002)))
        .find(|e| {
            if profile {
                e["kind"] == 0 && e["pubkey"] == value
            } else {
                e["id"] == value
            }
        })
        .ok_or_else(|| failure("not-found", "no fixture event for reference"))?;
    let wire = WireEvent {
        id: &event["id"],
        pubkey: &event["pubkey"],
        created_at: &event["created_at"],
        kind: &event["kind"],
        tags: &event["tags"],
        content: &event["content"],
        sig: &event["sig"],
    };
    Ok(resource(
        serde_json::to_vec(&wire).expect("fixture event JSON"),
        "application/json",
    ))
}
