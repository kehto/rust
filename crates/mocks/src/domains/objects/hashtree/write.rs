//! Build deterministic fixture trees and synthetic kind 30064 root events.
//! Nothing is signed, encrypted or sent to a remote host.

use super::super::refs::{cid, encode_bech32, valid_path};
use super::{Outcome, limit, options, pin_at, read, signed_in};
use crate::{
    FIXTURES, MockRouteContext, build_mock_event,
    domains::{files::payload, increment},
    encode_base64, is_hex, mock_hex, mock_pubkey, placeholder_sha256, sniff_mime,
    store::{items, strings, text},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub(super) fn visibility<'a>(request: &'a Value, default: &'a str) -> Outcome<&'a str> {
    match request["visibility"].as_str().unwrap_or(default) {
        name @ ("public" | "unencrypted" | "private" | "link-visible") => Ok(name),
        _ => Err("unsupported-visibility"),
    }
}

pub(super) fn make_cid(hash: &str, visibility: &str) -> Outcome {
    let key = (visibility != "unencrypted").then(|| mock_hex(&format!("chk:{hash}"), 64));
    cid(hash, key.as_deref()).ok_or("invalid-cid")
}

#[derive(Default)]
struct Batch {
    nodes: BTreeMap<String, Value>,
    digests: BTreeMap<String, String>,
}

impl Batch {
    fn file(&mut self, bytes: &[u8], name: Option<&str>, mime: Option<&str>) -> String {
        let hash = placeholder_sha256(bytes);
        let name = name.unwrap_or(&hash);
        let mime = mime.unwrap_or_else(|| sniff_mime(bytes));
        let node =
            json!({"hash":hash,"type":"file","name":name,"mime":mime,"bytes":encode_base64(bytes)});
        self.nodes.insert(hash.clone(), node);
        self.digests
            .insert(hash.clone(), hex::encode(Sha256::digest(bytes)));
        hash
    }

    fn directory(&mut self, name: &str, tree: Tree) -> String {
        let mut children: Vec<_> = tree.0.into_iter().collect();
        children.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
        let mut labels = Vec::new();
        let mut entries = Vec::new();
        for (name, child) in children {
            let hash = match child {
                Child::Stored(hash) => hash,
                Child::Branch(next) => self.directory(&name, next),
            };
            labels.push(format!("{name}={hash}"));
            entries.push(json!({"name":name,"hash":hash}));
        }
        let hash = mock_hex(&format!("htree:dir:{}", labels.join(",")), 64);
        self.nodes.insert(
            hash.clone(),
            json!({"type":"dir","hash":hash,"name":name,"entries":entries}),
        );
        hash
    }

    fn finish(self, c: &MockRouteContext<'_>, state: &mut Value, hash: &str, size: u64) -> Outcome {
        let options = &c.message["request"]["options"];
        let cid = make_cid(hash, visibility(options, "public")?)?;
        let root = &self.nodes[hash];
        let entry = read::entry(root, text(&root["name"]), cid["key"].as_str());
        for (id, node) in self.nodes {
            state["nodes"][id] = node;
        }
        for (id, digest) in self.digests {
            state["_digests"][id] = digest.into();
        }
        if options["pin"] == true {
            pin_at(c, state, &cid, size);
        }
        Ok(json!({"ok":true,"entry":entry,"cid":cid,"size":size}))
    }
}

enum Child {
    Stored(String),
    Branch(Tree),
}

#[derive(Default)]
struct Tree(BTreeMap<String, Child>);

impl Tree {
    fn insert(&mut self, path: &str, hash: String) -> Outcome<()> {
        let mut parts = path.split('/');
        let name = parts.next_back().ok_or("invalid-path")?;
        let mut parent = self;
        for part in parts {
            let child = parent
                .0
                .entry(part.into())
                .or_insert_with(|| Child::Branch(Self::default()));
            let Child::Branch(branch) = child else {
                return Err("invalid-tree");
            };
            parent = branch;
        }
        if parent.0.insert(name.into(), Child::Stored(hash)).is_some() {
            return Err("invalid-tree");
        }
        Ok(())
    }
}

pub(super) fn put_bytes(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let request = &c.message["request"];
    let bytes = payload(&request["data"]).ok_or("invalid-bytes")?;
    let size = bytes.len() as u64;
    if size > limit(c, "maxWriteBytes") {
        return Err("too-large");
    }
    let options = &request["options"];
    let filename = options["filename"].as_str();
    if filename.is_some_and(|name| !valid_path(name) || name.contains('/')) {
        return Err("invalid-path");
    }
    let mut batch = Batch::default();
    let hash = batch.file(&bytes, filename, options["mime"].as_str());
    batch.finish(c, state, &hash, size)
}

pub(super) fn put_tree(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let mut batch = Batch::default();
    let mut tree = Tree::default();
    let mut size = 0;
    let entries = items(&c.message["request"]["entries"]);
    if entries.is_empty() {
        return Err("invalid-tree");
    }
    if entries.len() > 4096 {
        return Err("too-large");
    }
    for entry in entries {
        let path = text(&entry["path"]);
        if !valid_path(path) || path.split('/').count() > 64 {
            return Err("invalid-path");
        }
        let id = if let Some(source) = entry.get("cid") {
            let id = text(&source["hash"]);
            let node = state["nodes"]
                .get(id)
                .or_else(|| batch.nodes.get(id))
                .ok_or("not-found")?;
            size += read::size(node);
            id.to_owned()
        } else {
            let bytes = payload(&entry["data"]).ok_or("invalid-request")?;
            size += bytes.len() as u64;
            batch.file(&bytes, path.rsplit('/').next(), entry["mime"].as_str())
        };
        if size > limit(c, "maxWriteBytes") {
            return Err("too-large");
        }
        tree.insert(path, id)?;
    }
    let root = batch.directory("", tree);
    batch.finish(c, state, &root, size)
}

pub(super) fn publish(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    request: &Value,
    cid: &Value,
    mode: &str,
) -> Outcome {
    let name = text(&request["treeName"]);
    if !valid_path(name) {
        return Err("invalid-path");
    }
    let user = options(c)["userPubkey"]
        .as_str()
        .map_or_else(|| mock_pubkey("alice"), String::from);
    if !is_hex(&user, 64) {
        return Err("not-signed-in");
    }
    let author = encode_bech32("npub", &hex::decode(&user).expect("validated pubkey"))
        .expect("32-byte npub");
    let mut tags = vec![
        json!(["d", name]),
        json!(["l", "hashtree"]),
        json!(["hash", cid["hash"]]),
        json!(["visibility", mode]),
    ];
    if mode == "public" && cid["key"].is_string() {
        tags.push(json!(["key", cid["key"]]));
    }
    let mut reference = format!("htree://{author}/{}", utf8_percent_encode(name, COMPONENT));
    let mut root = json!({"cid":cid,"treeName":name,"author":user,"visibility":mode});
    if mode == "link-visible" {
        let secret = request["shareSecret"]
            .as_str()
            .map_or_else(|| mock_hex(&format!("share:{name}"), 64), String::from);
        if !is_hex(&secret, 64) {
            return Err("invalid-request");
        }
        reference.push_str(&format!("#k={secret}"));
        root["shareSecret"] = secret.into();
    } else if mode == "private" {
        reference.push_str("#private");
    }
    let revision = increment(&mut state["counters"]["root"]);
    let event = build_mock_event(
        &format!("hashtree:root:{user}:{name}:{revision}"),
        &json!({
            "kind":30064,"tags":tags,"pubkey":user,"content":text(&request["content"]),"created_at":c.now_ms/1000
        }),
    );
    root["event"] = event.clone();
    state["roots"][format!("{user}/{name}")] = root;
    let mut relays = json!({});
    for relay in strings(
        request
            .get("relays")
            .unwrap_or(&FIXTURES["MOCK_RELAY_URLS"]),
    ) {
        relays[relay] = true.into();
    }
    Ok(json!({"ok":true,"eventId":event["id"],"event":event,"ref":reference,"relays":relays}))
}

pub(super) fn publish_root(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let request = &c.message["request"];
    let cid = &request["cid"];
    let hash = text(&cid["hash"]);
    if hash.is_empty() || text(&request["treeName"]).is_empty() {
        return Err("invalid-request");
    }
    if !signed_in(c) {
        return Err("not-signed-in");
    }
    if state["nodes"].get(hash).is_none() {
        return Err("not-found");
    }
    if cid.get("key").is_some_and(|v| !is_hex(text(v), 64)) {
        return Err("invalid-cid");
    }
    let mode = visibility(request, "public")?;
    publish(c, state, request, cid, mode)
}
