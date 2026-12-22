//! NAP-BLOSSOM, napplet/naps PR 71 at 5e74daa4. Server origins partition an
//! offline fixture store. Like kehto/web the mock uses synthetic digest labels,
//! image bytes and event signatures. It never authenticates or contacts a server.

mod servers;

use super::{
    blob_hash, config, encode_base64, extension_for_mime, max_bytes, payload, placeholder_bytes,
    placeholder_sha256,
};
use crate::{
    MockOptions, MockRouteContext, decode_base64, is_hex, mock_hex,
    store::{strings, text},
};
use serde_json::{Value, json};
use std::ops::Range;

pub(super) fn initial(state: &mut Value, options: &MockOptions) {
    servers::initial(state, config(options, "blossom"));
}

fn failure(status: u16, error: &str) -> Value {
    json!({"ok":false,"status":status,"error":error})
}

fn describe(blob: &Value, origin: &str) -> Value {
    let mime = text(&blob["type"]);
    let hash = text(&blob["sha256"]);
    let url = format!("{origin}/{hash}{}", extension_for_mime(mime));
    json!({"url":url,"sha256":hash,"size":blob["size"],"type":mime,"uploaded":blob["uploaded"],
        "nip94":[["url",url],["m",mime],["x",hash],["size",blob["size"].to_string()]]})
}

fn byte_range(range: &str, size: usize) -> Option<Range<usize>> {
    let (a, b) = range.strip_prefix("bytes=")?.split_once('-')?;
    if !a.bytes().chain(b.bytes()).all(|n| n.is_ascii_digit()) {
        return None;
    }
    let (start, end) = if a.is_empty() {
        (size.saturating_sub(b.parse().ok()?), size)
    } else {
        let end = if b.is_empty() {
            size
        } else {
            b.parse::<usize>().ok()?.saturating_add(1).min(size)
        };
        (a.parse().ok()?, end)
    };
    (start < end).then_some(start..end)
}

fn get(blob: &Value, request: &Value) -> Value {
    let bytes = decode_base64(text(&blob["bytes"])).expect("stored fixture bytes");
    let (chunk, status) = if let Some(spec) = request.get("range") {
        let Some(range) = byte_range(text(spec), bytes.len()) else {
            return json!({"ok":false,"status":416,"headers":{"contentType":blob["type"]},"error":"invalid-request"});
        };
        (&bytes[range], 206)
    } else {
        (bytes.as_slice(), 200)
    };
    json!({"ok":true,"status":status,"blob":chunk,"headers":{
        "contentType":blob["type"],"contentLength":chunk.len(),"acceptRanges":"bytes"}})
}

fn present(blob: &Value, origin: &str) -> bool {
    strings(&blob["servers"]).any(|url| url == origin)
}

fn find(state: &mut Value, route: &str, request: &Value, origin: &str) -> Value {
    let hash = text(&request["sha256"]);
    if !is_hex(hash, 64) {
        return failure(0, "invalid-hash");
    }
    if !present(&state["blobs"][hash], origin) {
        let mut result = failure(404, "not-found");
        if route != "blossom.delete" {
            result["headers"] = json!({});
        }
        return result;
    }
    let blob = &mut state["blobs"][hash];
    match route {
        "blossom.check" => json!({"ok":true,"status":200,"headers":{
            "contentType":blob["type"],"contentLength":blob["size"],"acceptRanges":"bytes"}}),
        "blossom.get" => get(blob, request),
        _ => {
            let servers = blob["servers"].as_array_mut().expect("blob replicas");
            servers.retain(|url| url != origin);
            if servers.is_empty() {
                state["blobs"]
                    .as_object_mut()
                    .expect("blob table")
                    .remove(hash);
            }
            json!({"ok":true,"status":200})
        }
    }
}

fn check(request: &Value, media: bool, max: u64) -> Value {
    if !is_hex(text(&request["sha256"]), 64) {
        return failure(0, "invalid-hash");
    }
    let (Some(size), Some(mime)) = (request["size"].as_u64(), request["type"].as_str()) else {
        return failure(0, "invalid-request");
    };
    if media && !mime.starts_with("image/") && !mime.starts_with("video/") {
        return failure(415, "unsupported-media-type");
    }
    if !media && size > max {
        return json!({"ok":false,"status":413,"error":"too-large","headers":{"reason":format!("max {max} bytes")}});
    }
    json!({"ok":true,"status":200,"headers":{}})
}

fn replicate(blob: &mut Value, origin: &str, existing: bool) -> Value {
    if !present(blob, origin) {
        blob["servers"]
            .as_array_mut()
            .expect("blob replicas")
            .push(json!(origin));
    }
    json!({"ok":true,"status":if existing {200}else{201},"descriptor":describe(blob,origin)})
}

fn store(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    request: &Value,
    origin: &str,
    opts: &Value,
) -> Value {
    let Some(mut bytes) = payload(&request["data"]) else {
        return failure(0, "invalid-request");
    };
    if request
        .get("size")
        .is_some_and(|n| n.as_u64() != Some(bytes.len() as u64))
    {
        return failure(0, "invalid-request");
    }
    let mut hash = placeholder_sha256(&bytes);
    if request.get("sha256").is_some_and(|n| n != &hash) {
        return failure(0, "hash-mismatch");
    }
    if bytes.len() as u64 > max_bytes(opts) {
        return failure(413, "too-large");
    }
    let mut mime = request["type"]
        .as_str()
        .unwrap_or("application/octet-stream");
    if c.route == "blossom.media" && mime.starts_with("image/") {
        let label = format!("media:{hash}");
        hash = mock_hex(&label, 64);
        bytes = placeholder_bytes(&label, (bytes.len() * 3 / 5).max(1));
        mime = "image/webp";
    }
    let blob = &mut state["blobs"][&hash];
    let existing = !blob.is_null();
    if !existing {
        *blob = json!({"sha256":hash,"type":mime,"bytes":encode_base64(&bytes),
            "size":bytes.len(),"uploaded":c.now_ms/1000,"uploader":servers::user(opts),"servers":[]});
    }
    replicate(blob, origin, existing)
}

fn mirror(state: &mut Value, request: &Value, origin: &str) -> Value {
    let url = text(&request["url"]);
    let Some(hash) = servers::origin(url).and_then(|_| url.rsplit('/').next().and_then(blob_hash))
    else {
        return failure(0, "invalid-request");
    };
    if request.get("sha256").is_some_and(|n| n != hash) {
        return failure(0, "hash-mismatch");
    }
    let Some(blob) = state["blobs"].get_mut(hash) else {
        return failure(404, "not-found");
    };
    let existing = present(blob, origin);
    replicate(blob, origin, existing)
}

fn list(state: &Value, request: &Value, origin: &str) -> Value {
    let author = text(&request["pubkey"]);
    if !is_hex(author, 64) {
        return json!({"ok":false,"status":0,"error":"invalid-request","blobs":[]});
    }
    let limit = request["limit"].as_u64().filter(|n| *n > 0).unwrap_or(100);
    let mut matches: Vec<_> = state["blobs"]
        .as_object()
        .expect("blob table")
        .values()
        .filter(|blob| blob["uploader"] == author && present(blob, origin))
        .collect();
    matches.sort_by_key(|blob| text(&blob["sha256"]));
    let start = matches
        .iter()
        .position(|blob| blob["sha256"] == request["cursor"])
        .map_or(0, |i| i + 1);
    let end = start
        .saturating_add(usize::try_from(limit).unwrap_or(usize::MAX))
        .min(matches.len());
    let blobs: Vec<_> = matches[start..end]
        .iter()
        .map(|blob| describe(blob, origin))
        .collect();
    let mut result = json!({"ok":true,"status":200,"blobs":blobs});
    if end < matches.len() {
        result["cursor"] = matches[end - 1]["sha256"].clone();
    }
    result
}

fn execute(c: &MockRouteContext<'_>, state: &mut Value, request: &Value, opts: &Value) -> Value {
    let Some(origin) = servers::origin(text(&request["server"])) else {
        return failure(0, "invalid-server");
    };
    let authenticated = matches!(
        c.route,
        "blossom.upload" | "blossom.mirror" | "blossom.media" | "blossom.delete"
    );
    if opts["signedIn"] == false && (authenticated || request["auth"] == "required") {
        return failure(0, "not-signed-in");
    }
    match c.route {
        "blossom.checkUpload" => check(request, false, max_bytes(opts)),
        "blossom.checkMedia" => check(request, true, max_bytes(opts)),
        "blossom.upload" | "blossom.media" => store(c, state, request, &origin, opts),
        "blossom.mirror" => mirror(state, request, &origin),
        "blossom.list" => list(state, request, &origin),
        _ => find(state, c.route, request, &origin),
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let opts = config(c.options, "blossom");
    let result = if matches!(
        c.route,
        "blossom.servers" | "blossom.addServer" | "blossom.removeServer" | "blossom.reorderServers"
    ) {
        servers::handle(c, state, opts)
    } else if c.message["request"].is_object() {
        execute(c, state, &c.message["request"], opts)
    } else {
        c.fail("invalid-request");
        return;
    };
    c.reply(json!({"result":result}));
}
