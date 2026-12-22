//! Immutable node reads and mutable-root resolution. Logical entry names
//! are never passed to a filesystem or a network client.

use super::super::refs::{cid, identifier_to_pubkey, parse_hashtree_ref, walk_hashtree};
use super::{Outcome, limit, signed_in};
use crate::{
    MockRouteContext, decode_base64,
    store::{items, text},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(in crate::domains::objects) fn initial(state: &mut Value) {
    let mut digests = json!({});
    for (hash, node) in state["nodes"].as_object().expect("Hashtree nodes") {
        if let Some(encoded) = node["bytes"].as_str() {
            let bytes = decode_base64(encoded).expect("bundled file data");
            digests[hash] = hex::encode(Sha256::digest(&bytes)).into();
        }
    }
    state["_digests"] = digests;
}

pub(super) struct Located<'a> {
    pub node: &'a Value,
    pub root: Value,
    pub path: String,
}

pub(super) fn locate<'a>(
    c: &MockRouteContext<'_>,
    state: &'a Value,
    reference: &str,
) -> Outcome<Located<'a>> {
    let parsed = parse_hashtree_ref(reference).ok_or("invalid-ref")?;
    let nodes = &state["nodes"];
    if let Some(cid) = parsed.get("cid") {
        let node = nodes.get(text(&cid["hash"])).ok_or("not-found")?;
        return Ok(Located {
            node,
            root: json!({"cid":cid}),
            path: text(&node["name"]).to_owned(),
        });
    }
    let author = identifier_to_pubkey(text(&parsed["identifier"])).ok_or("invalid-identifier")?;
    let name = text(&parsed["treePath"]);
    let root = state["roots"]
        .get(format!("{author}/{name}"))
        .ok_or("not-found")?;
    if root["visibility"] == "private" && !signed_in(c) {
        return Err("not-signed-in");
    }
    if root["visibility"] == "link-visible" && parsed["shareSecret"] != root["shareSecret"] {
        return Err("missing-key");
    }
    let entry = text(&parsed["entryPath"]);
    let segments = entry
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let node = walk_hashtree(nodes, text(&root["cid"]["hash"]), &segments).ok_or("not-found")?;
    let path = if entry.is_empty() { name } else { entry }.to_owned();
    Ok(Located {
        node,
        path,
        root: json!({"cid":root["cid"],"ref":parsed,
            "rootResult":{"event":root["event"]},"eventId":root["event"]["id"],
            "author":root["author"],"treeName":root["treeName"],"visibility":root["visibility"]
        }),
    })
}

pub(super) fn size(node: &Value) -> u64 {
    let bytes = text(&node["bytes"]);
    (bytes.trim_end_matches('=').len() * 3 / 4) as u64
}

pub(super) fn entry(node: &Value, path: &str, key: Option<&str>) -> Value {
    let cid = cid(text(&node["hash"]), key).expect("internal Hashtree identifier");
    let mut metadata = json!({"path":path,"type":node["type"],"cid":cid,"name":node["name"]});
    if node["type"] == "file" {
        metadata["size"] = size(node).into();
        metadata["mime"] = node["mime"].clone();
    }
    metadata
}

pub(super) fn list_entries(state: &Value, node: &Value, recursive: bool, max: u64) -> Vec<Value> {
    let mut list = Vec::new();
    let mut pending = vec![(node, String::new())];
    while let Some((current, path)) = pending.pop() {
        if !path.is_empty() {
            list.push(entry(current, &path, None));
            if list.len() as u64 > max {
                break;
            }
        }
        if path.is_empty() || recursive {
            for child in items(&current["entries"]).iter().rev() {
                let name = text(&child["name"]);
                let full = if path.is_empty() {
                    name.into()
                } else {
                    format!("{path}/{name}")
                };
                pending.push((&state["nodes"][text(&child["hash"])], full));
            }
        }
    }
    list
}

fn listing(state: &Value, location: Located<'_>, options: &Value) -> Outcome {
    if location.node["type"] != "dir" {
        return Err("not-directory");
    }
    let max = options["limit"].as_u64().unwrap_or(4096).min(4096);
    let mut entries = list_entries(state, location.node, options["recursive"] == true, max);
    let total = entries.len() as u64;
    let mut result = json!({"ok":true,"root":location.root});
    if total > max {
        entries.truncate(max as usize);
        result["truncated"] = true.into();
    }
    result["entries"] = entries.into();
    Ok(result)
}

fn read_file(
    c: &MockRouteContext<'_>,
    state: &Value,
    location: Located<'_>,
    metadata: Value,
) -> Outcome {
    if location.node["type"] == "dir" {
        return Err("is-directory");
    }
    let options = &c.message["options"];
    let max = limit(c, "maxReadBytes");
    let length = options["length"].as_u64().unwrap_or(max);
    if length > max {
        return Err("too-large");
    }
    let bytes = decode_base64(text(&location.node["bytes"])).ok_or("fetch-failed")?;
    let hash = text(&location.node["hash"]);
    if state["_digests"][hash] != hex::encode(Sha256::digest(&bytes)) {
        return Err("fetch-failed");
    }
    let start = options["offset"]
        .as_u64()
        .unwrap_or(0)
        .min(bytes.len() as u64);
    let length = length.min(options["maxBytes"].as_u64().unwrap_or(max));
    let end = start.saturating_add(length).min(bytes.len() as u64);
    Ok(
        json!({"ok":true,"blob":&bytes[start as usize..end as usize],"entry":metadata,"root":location.root}),
    )
}

pub(super) fn read(c: &MockRouteContext<'_>, state: &Value) -> Outcome {
    let reference = text(&c.message["ref"]);
    if c.route == "hashtree.parseRef" {
        let parsed = parse_hashtree_ref(reference).ok_or("invalid-ref")?;
        return Ok(json!({"ok":true,"ref":parsed}));
    }
    let found = locate(c, state, reference)?;
    match c.route {
        "hashtree.resolve" => Ok(json!({"ok":true,"root":found.root})),
        "hashtree.list" => listing(state, found, &c.message["options"]),
        _ => {
            let metadata = entry(found.node, &found.path, found.root["cid"]["key"].as_str());
            if c.route == "hashtree.stat" {
                Ok(json!({"ok":true,"entry":metadata}))
            } else {
                read_file(c, state, found, metadata)
            }
        }
    }
}
