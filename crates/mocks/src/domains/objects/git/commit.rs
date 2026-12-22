//! Atomic edits to byte-named Git trees. No path reaches the host filesystem.

use super::{
    DEFAULT_GIT_IDENTITY, GitObjectKind, GitObjectStore, GitTreeEntryRaw, GitTreeMode, Reply,
    commit_id, error, invalid, object_store, store::Commit,
};
use crate::{
    decode_base64,
    store::{items, text},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Path = Vec<Vec<u8>>;

struct Change {
    path: Path,
    put: Option<(GitTreeMode, Vec<u8>)>,
}

fn path(entry: &Value) -> Result<Path, Value> {
    let path = entry["path"]
        .as_str()
        .and_then(decode_base64)
        .ok_or_else(|| invalid("invalid path"))?;
    let mut segments = Vec::new();
    for segment in path.split(|&byte| byte == b'/') {
        if matches!(segment, b"" | b"." | b"..")
            || segment.eq_ignore_ascii_case(b".git")
            || segment.contains(&0)
            || segment.contains(&b'\\')
        {
            return Err(invalid("invalid path"));
        }
        if segments.len() >= 64 {
            return Err(error("too-large"));
        }
        segments.push(segment.to_vec());
    }
    Ok(segments)
}

fn change(entry: &Value) -> Result<Change, Value> {
    let fields = entry.as_object().ok_or_else(|| error("invalid-request"))?;
    let put = match text(&entry["action"]) {
        "put" => {
            if fields.len() != 4
                || !["path", "data", "mode"]
                    .iter()
                    .all(|field| fields.contains_key(*field))
            {
                return Err(invalid("put needs path, action, mode, data"));
            }
            let mode = match text(&entry["mode"]) {
                "100644" => GitTreeMode::File,
                "100755" => GitTreeMode::Executable,
                _ => return Err(invalid("invalid mode")),
            };
            let data = entry["data"]
                .as_str()
                .and_then(decode_base64)
                .ok_or_else(|| invalid("invalid data"))?;
            Some((mode, data))
        }
        "delete" => {
            if fields.len() != 2 || !fields.contains_key("path") {
                return Err(invalid("delete takes path and action only"));
            }
            None
        }
        _ => return Err(invalid("invalid action")),
    };
    Ok(Change {
        path: path(entry)?,
        put,
    })
}

fn changes(raw: &Value) -> Result<Vec<Change>, Value> {
    let rows = items(raw);
    if rows.is_empty() {
        return Err(invalid("changes must be non-empty"));
    }
    if rows.len() > 1024 {
        return Err(error("too-large"));
    }
    let changes = rows.iter().map(change).collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    for change in &changes {
        if !seen.insert(&change.path) {
            return Err(invalid("paths overlap"));
        }
    }
    // A sorted set puts descendants directly after their parent. Keep the
    // original request order for application and conflict reporting.
    for (left, right) in seen.iter().zip(seen.iter().skip(1)) {
        if right.starts_with(left) {
            return Err(json!({"code":"conflict","message":"paths overlap"}));
        }
    }
    Ok(changes)
}

#[derive(Default)]
struct Tree(BTreeMap<Vec<u8>, Node>);

enum Node {
    Directory(Tree),
    File(GitTreeMode, String),
}

impl Tree {
    fn load(store: &GitObjectStore, oid: &str) -> Result<Self, Value> {
        let object = store.get(oid).ok_or_else(|| error("integrity"))?;
        let entries =
            GitTreeEntryRaw::decode_tree(&object.body).ok_or_else(|| error("integrity"))?;
        let mut tree = Self::default();
        for entry in entries {
            let node = if entry.mode == GitTreeMode::Tree {
                Node::Directory(Self::load(store, &entry.oid)?)
            } else {
                Node::File(entry.mode, entry.oid)
            };
            tree.0.insert(entry.name, node);
        }
        Ok(tree)
    }

    fn apply(&mut self, store: &mut GitObjectStore, change: Change) -> Result<(), Value> {
        let (name, parents) = change
            .path
            .split_last()
            .expect("validated nonempty Git path");
        let mut level = self;
        for segment in parents {
            if change.put.is_none() && !level.0.contains_key(segment) {
                return Err(error("not-found"));
            }
            let node = level
                .0
                .entry(segment.clone())
                .or_insert_with(|| Node::Directory(Self::default()));
            let Node::Directory(next) = node else {
                return Err(
                    json!({"code":"conflict","message":format!("{} is not a tree",String::from_utf8_lossy(segment))}),
                );
            };
            level = next;
        }
        let current = level.0.get(name);
        if let Some((mode, data)) = change.put {
            if !matches!(
                current,
                None | Some(Node::File(GitTreeMode::File | GitTreeMode::Executable, _))
            ) {
                return Err(json!({"code":"conflict","message":"put replaces only regular files"}));
            }
            let oid = store.put(GitObjectKind::Blob, data);
            level.0.insert(name.clone(), Node::File(mode, oid));
        } else {
            match current {
                None => return Err(error("not-found")),
                Some(Node::Directory(_)) => {
                    return Err(json!({"code":"conflict","message":"cannot delete a tree"}));
                }
                Some(Node::File(..)) => {
                    level.0.remove(name);
                }
            }
        }
        Ok(())
    }

    fn save(self, store: &mut GitObjectStore) -> Option<String> {
        let mut entries = Vec::new();
        for (name, node) in self.0 {
            let (mode, oid) = match node {
                Node::File(mode, oid) => (mode, oid),
                Node::Directory(child) => {
                    let Some(oid) = child.save(store) else {
                        continue;
                    };
                    (GitTreeMode::Tree, oid)
                }
            };
            entries.push(GitTreeEntryRaw { name, mode, oid });
        }
        (!entries.is_empty()).then(|| store.tree(entries))
    }
}

pub(super) fn create(state: &mut Value, request: &Value, options: &Value) -> Reply {
    let message = text(&request["message"]);
    if message.is_empty() || message.contains('\0') {
        return Err(invalid("invalid message"));
    }
    let parent = (!request["parent"].is_null())
        .then(|| commit_id(state, &request["parent"]))
        .transpose()?;
    let edits = changes(&request["changes"])?;
    // Work on a private copy. Publish all new objects together after the
    // entire change set has passed validation and capacity checks.
    let mut store = object_store(state);
    let mut tree = if let Some(parent) = parent {
        let object = store
            .get(parent)
            .expect("verified parent in transaction snapshot");
        Tree::load(&store, Commit::parse(&object.body).tree)?
    } else {
        Tree::default()
    };
    for edit in edits {
        tree.apply(&mut store, edit)?;
    }
    let root = tree
        .save(&mut store)
        .unwrap_or_else(|| store.tree(Vec::new()));
    let identity = options["identity"].as_str().unwrap_or(DEFAULT_GIT_IDENTITY);
    let oid = store.commit(&root, parent, identity, message);
    if store.size() > 16_384 || store.byte_len() > 16 * 1024 * 1024 {
        return Err(error("too-large"));
    }
    state["store"] = json!(store);
    Ok(json!({"oid":oid}))
}
