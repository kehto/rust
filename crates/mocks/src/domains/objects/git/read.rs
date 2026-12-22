//! Verified object reads and endpoint-bound snapshots.

use super::{
    GitObjectKind, Reply, error, invalid, require_room,
    store::{Commit, GitTreeEntryRaw},
    verify,
};
use crate::{
    MockRouteContext,
    domains::increment,
    encode_base64,
    store::{items, text},
};
use serde_json::{Value, json};

fn integer(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n < (1 << 53))
}

fn page(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    options: &Value,
    args: &str,
    build: impl FnOnce(&Value) -> Vec<Value>,
) -> Reply {
    let m = c.message;
    let limit = m
        .get("limit")
        .map_or_else(
            || Some(options["pageSize"].as_u64().unwrap_or(100)),
            integer,
        )
        .filter(|n| *n != 0)
        .ok_or_else(|| invalid("limit must be positive"))?;
    let owner = text(&m["repository"]);
    let snapshots = &state["handles"][owner]["snapshots"];
    // NAP-GIT requires the caller to repeat even an omitted limit. An
    // unissued offset cannot be used to consume or delete a snapshot.
    let bound = format!("{args}|{limit}");
    let explicit = m.get("limit").is_some();
    let (key, offset, entries) = if let Some(cursor) = m.get("cursor") {
        let (key, _) = text(cursor)
            .split_once(':')
            .ok_or_else(|| error("invalid-cursor"))?;
        let snapshot = &snapshots[key];
        if snapshot["args"] != bound
            || snapshot["explicit"] != explicit
            || &snapshot["next"] != cursor
        {
            return Err(error("invalid-cursor"));
        }
        (
            key.to_owned(),
            snapshot["offset"].as_u64().expect("issued page offset") as usize,
            items(&snapshot["items"]).to_vec(),
        )
    } else {
        require_room(snapshots)?;
        let entries = build(state);
        let id = increment(&mut state["counters"]["cursor"]);
        (format!("c{id}"), 0, entries)
    };
    let end = offset
        .saturating_add(usize::try_from(limit).unwrap_or(usize::MAX))
        .min(entries.len());
    let snapshots = &mut state["handles"][owner]["snapshots"];
    let next = if end < entries.len() {
        let next = format!("{key}:{end}");
        snapshots[&key] =
            json!({"args":bound,"explicit":explicit,"offset":end,"items":entries,"next":next});
        Some(next)
    } else {
        snapshots
            .as_object_mut()
            .expect("Git snapshot map")
            .remove(&key);
        None
    };
    Ok(json!({"entries": &entries[offset..end], "next":next}))
}

pub(super) fn refs(c: &MockRouteContext<'_>, state: &mut Value, options: &Value) -> Reply {
    page(c, state, options, "refs", |state| {
        let mut refs = state["refs"]
            .as_object()
            .expect("Git reference map")
            .iter()
            .collect::<Vec<_>>();
        refs.sort_unstable_by_key(|(name, _)| *name);
        refs.into_iter()
            .map(|(name, oid)| json!({"ref":name,"oid":oid}))
            .collect()
    })
}

pub(super) fn get(c: &MockRouteContext<'_>, state: &mut Value, options: &Value) -> Reply {
    let m = c.message;
    let oid = text(&m["oid"]);
    let object = verify(state, oid)?;
    let mut result = json!({"oid":oid,"kind":object.kind,"size":object.body.len()});
    if object.kind != GitObjectKind::Tree && (m.get("cursor").is_some() || m.get("limit").is_some())
    {
        return Err(invalid("cursor/limit are valid only for trees"));
    }
    match object.kind {
        GitObjectKind::Blob => {}
        GitObjectKind::Commit => {
            let commit = Commit::parse(&object.body);
            result["commit"] = json!({"tree":commit.tree,"parents":commit.parents,
                "author":encode_base64(commit.author.as_bytes()),
                "committer":encode_base64(commit.committer.as_bytes()),
                "message":encode_base64(commit.message.as_bytes())});
        }
        GitObjectKind::Tag => {
            let line = std::str::from_utf8(&object.body)
                .ok()
                .and_then(|s| s.lines().next());
            let target = line
                .and_then(|s| s.strip_prefix("object "))
                .ok_or_else(|| error("integrity"))?;
            result["target"] = target.into();
        }
        GitObjectKind::Tree => {
            let mut entries =
                GitTreeEntryRaw::decode_tree(&object.body).ok_or_else(|| error("integrity"))?;
            let mut tree_page = page(c, state, options, &format!("get:{oid}"), |_| {
                entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                entries.into_iter().map(|entry|json!({"name":encode_base64(&entry.name),"mode":entry.mode,"oid":entry.oid})).collect()
            })?;
            result["entries"] = tree_page["entries"].take();
            result["next"] = tree_page["next"].take();
        }
    }
    Ok(result)
}

pub(super) fn read(m: &Value, state: &Value, options: &Value) -> Reply {
    let Some((offset, length)) = integer(&m["offset"]).zip(integer(&m["length"])) else {
        return Err(invalid("offset and length must be non-negative integers"));
    };
    if length > options["maxReadBytes"].as_u64().unwrap_or(1 << 20) {
        return Err(error("too-large"));
    }
    let body = verify(state, text(&m["oid"]))?.body;
    let start = offset.min(body.len() as u64) as usize;
    let end = (offset + length).min(body.len() as u64) as usize;
    Ok(
        json!({"data":encode_base64(&body[start..end]),"offset":offset,"size":body.len(),"eof":end==body.len()}),
    )
}
