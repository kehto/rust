//! Validate every affected path before modifying the locked in-memory tree.

use super::{FsResult, MAX_DEPTH, Policy, emit, file_bytes, node, node_mut, parse, split, within};
use crate::{MockRouteContext, decode_base64, domains::increment, encode_base64, store::text};
use serde_json::{Value, json};

// A tiny patch at an untrusted offset must not allocate an unbounded sparse file.
const FILE_CAP: usize = 100 * 1024 * 1024;

fn parent_dir(state: &Value, path: &str) -> FsResult<()> {
    let parent = node(state, split(path).0).ok_or("not-found")?;
    if parent["kind"] != "directory" {
        return Err("not-a-directory");
    }
    Ok(())
}

fn add(state: &mut Value, path: &str, mut entry: Value, now: u64) {
    let (parent, name) = split(path);
    entry["ordinal"] = json!(increment(&mut state["counters"]["inserted"]));
    let dir = node_mut(state, parent);
    dir["children"][name] = entry;
    dir["modifiedAt"] = json!(now);
}

fn take(state: &mut Value, path: &str, now: u64) -> Value {
    let (parent, name) = split(path);
    let dir = node_mut(state, parent);
    dir["modifiedAt"] = json!(now);
    dir["children"]
        .as_object_mut()
        .expect("directory entries")
        .remove(name)
        .expect("authorized source")
}

pub(super) fn put(state: &mut Value, path: &str, bytes: &[u8], now: u64) -> FsResult<&'static str> {
    parent_dir(state, path)?;
    if node(state, path).is_some_and(|entry| entry["kind"] != "file") {
        return Err("not-a-file");
    }
    let revision = format!("r{}", 100 + increment(&mut state["counters"]["revision"]));
    let data = encode_base64(bytes);
    if node(state, path).is_some() {
        let file = node_mut(state, path);
        file["bytes"] = json!(data);
        file["modifiedAt"] = json!(now);
        file["revision"] = json!(revision);
        Ok("modified")
    } else {
        let file = json!({"name":split(path).1,"kind":"file","bytes":data,
            "createdAt":now,"modifiedAt":now,"revision":revision});
        add(state, path, file, now);
        Ok("created")
    }
}

fn next_content(current: Option<&Value>, opts: &Value, data: Vec<u8>) -> FsResult<Vec<u8>> {
    let mode = opts.get("mode").map_or("replace", text);
    if (mode == "patch") != opts.get("offset").is_some() {
        return Err("invalid-data");
    }
    let mut bytes = match mode {
        "replace" => return Ok(data),
        "patch" | "append" => current.map_or_else(|| Ok(vec![]), file_bytes)?,
        _ => return Err("invalid-data"),
    };
    let start = if mode == "append" {
        bytes.len()
    } else {
        let offset = opts["offset"].as_u64().ok_or("invalid-data")?;
        usize::try_from(offset).unwrap_or(usize::MAX)
    };
    let end = start.saturating_add(data.len());
    if end > FILE_CAP {
        return Err("too-large");
    }
    bytes.resize(end.max(bytes.len()), 0);
    bytes[start..end].copy_from_slice(&data);
    Ok(bytes)
}

pub(super) fn write(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    policy: &Policy,
    path: &str,
) -> FsResult {
    let data = c.message["data"]
        .as_str()
        .and_then(decode_base64)
        .ok_or("invalid-data")?;
    let size = data.len();
    if size as u64 > policy.limit("maxWriteBytes") || size > FILE_CAP {
        return Err("too-large");
    }
    if path == "/" {
        return Err("invalid-path");
    }
    let opts = &c.message["options"];
    let existing = node(state, path);
    if let Some(file) = existing {
        policy.authorize(path, "write")?;
        if file["kind"] != "file" {
            return Err("not-a-file");
        }
        if opts["ifAbsent"] == true {
            return Err("conflict");
        }
    } else {
        policy.authorize(path, "create")?;
        policy.authorize(split(path).0, "create")?;
    }
    if let Some(revision) = opts.get("ifRevision")
        && existing.is_none_or(|file| file["revision"] != *revision)
    {
        return Err("conflict");
    }
    let bytes = next_content(existing, opts, data)?;
    let kind = put(state, path, &bytes, c.now_ms)?;
    emit(c.mailbox, policy, state, path, kind, None);
    Ok(json!({"result":{"bytesWritten":size,"size":bytes.len()}}))
}

pub(super) fn mkdir(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    policy: &Policy,
    path: &str,
) -> FsResult {
    let root = policy.authorize(path, "create")?;
    if node(state, path).is_some() {
        if c.message["path"] != path {
            return Err("conflict");
        }
        return Err("already-exists");
    }
    let recursive = c.message["options"]["recursive"] == true;
    let mut missing = Vec::new();
    let mut parent = path;
    while node(state, parent).is_none() {
        if !recursive && !missing.is_empty() {
            return Err("not-found");
        }
        missing.push(parent);
        parent = split(parent).0;
        if policy.authorize(parent, "create")?["path"] != root["path"] {
            return Err("policy-denied");
        }
    }
    if node(state, parent).expect("existing parent")["kind"] != "directory" {
        return Err("not-a-directory");
    }
    for path in missing.into_iter().rev() {
        let child = json!({"kind":"directory","name":split(path).1,"children":{},"createdAt":c.now_ms,"modifiedAt":c.now_ms});
        add(state, path, child, c.now_ms);
        emit(c.mailbox, policy, state, path, "created", None);
    }
    Ok(json!({}))
}

pub(super) fn remove(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    policy: &Policy,
    path: &str,
) -> FsResult {
    let entry = policy.existing(state, path, "delete")?;
    // Policy is uniform inside a root. Never remove the root itself or a
    // subtree containing another mount, even if its parent is writable.
    if policy.has_mount(path) {
        return Err("policy-denied");
    }
    if c.message["recursive"] != true
        && entry["children"].as_object().is_some_and(|o| !o.is_empty())
    {
        return Err("conflict");
    }
    take(state, path, c.now_ms);
    emit(c.mailbox, policy, state, path, "deleted", None);
    Ok(json!({}))
}

fn depth(node: &Value) -> usize {
    node["children"]
        .as_object()
        .and_then(|children| children.values().map(|n| depth(n) + 1).max())
        .unwrap_or_default()
}

pub(super) fn move_entry(c: &MockRouteContext<'_>, state: &mut Value, policy: &Policy) -> FsResult {
    let from = parse(text(&c.message["fromPath"]))?;
    let to = parse(text(&c.message["toPath"]))?;
    let entry = policy.existing(state, &from, "delete")?;
    if policy.root(&from)?["path"] != policy.root(&to).map_err(|_| "unsupported")?["path"] {
        return Err("unsupported");
    }
    policy.authorize(&to, "create")?;
    if node(state, &to).is_some() {
        if c.message["toPath"] != to {
            return Err("conflict");
        }
        return Err("already-exists");
    }
    if within(&from, &to) {
        return Err("conflict");
    }
    if policy.has_mount(&from) || policy.has_mount(&to) {
        return Err("policy-denied");
    }
    policy.authorize(split(&to).0, "create")?;
    parent_dir(state, &to)?;
    if depth(entry) + to.matches('/').count() > MAX_DEPTH {
        return Err("too-large");
    }
    let mut entry = take(state, &from, c.now_ms);
    entry["name"] = json!(split(&to).1);
    entry["modifiedAt"] = json!(c.now_ms);
    add(state, &to, entry, c.now_ms);
    emit(c.mailbox, policy, state, &to, "moved", Some(&from));
    Ok(json!({}))
}
