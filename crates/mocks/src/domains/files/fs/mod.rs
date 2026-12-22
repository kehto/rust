//! NAP-FS, napplet/naps PR 88 at bd1b9e91. The complete virtual tree lives
//! under the service lock. No path is translated into a host operating system path.

mod mutations;

use super::{config, encode_base64};
use crate::{
    FIXTURES, MockOptions, MockRouteContext, MockService, decode_base64,
    domains::increment,
    handler::Mailbox,
    linux_distros,
    store::{items, strings, text},
};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

type FsResult<T = Value> = Result<T, &'static str>;

// Bound the depth of nested fixture nodes, including when a subtree is moved.
const MAX_DEPTH: usize = 128;

fn parse(path: &str) -> FsResult<String> {
    if path == "/" {
        return Ok(path.to_owned());
    }
    let suffix = path.strip_prefix('/').ok_or("invalid-path")?;
    let forbidden = |c: char| {
        c.is_control()
            || matches!(c, '\\'|'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    };
    if suffix.chars().any(forbidden) || suffix.split('/').count() > MAX_DEPTH {
        return Err("invalid-path");
    }
    for segment in suffix.split('/') {
        let bytes = segment.as_bytes();
        let drive = bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic();
        if matches!(segment, "" | "." | "..") || drive || segment.eq_ignore_ascii_case("file:") {
            return Err("invalid-path");
        }
    }
    Ok(path.nfc().collect())
}

fn within(root: &str, path: &str) -> bool {
    root == "/"
        || root == path
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn split(path: &str) -> (&str, &str) {
    let (parent, name) = path.rsplit_once('/').expect("parsed absolute path");
    (if parent.is_empty() { "/" } else { parent }, name)
}

fn node<'a>(state: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('/')
        .filter(|p| !p.is_empty())
        .try_fold(&state["root"], |node, part| node["children"].get(part))
}

fn node_mut<'a>(state: &'a mut Value, path: &str) -> &'a mut Value {
    path.split('/')
        .filter(|p| !p.is_empty())
        .fold(&mut state["root"], |node, part| &mut node["children"][part])
}

fn file_bytes(node: &Value) -> FsResult<Vec<u8>> {
    decode_base64(node["bytes"].as_str().ok_or("not-a-file")?).ok_or("io-error")
}

struct Policy {
    roots: Vec<Value>,
    limits: Value,
}

impl Policy {
    fn new(options: &MockOptions) -> Self {
        let config = config(options, "fs");
        let roots = items(config.get("roots").unwrap_or(&FIXTURES["DEFAULT_FS_ROOTS"]))
            .iter()
            .filter_map(|root| {
                let path = parse(text(&root["path"])).ok()?;
                let mut root = root.clone();
                root["path"] = json!(path);
                Some(root)
            })
            .collect();
        let mut limits = FIXTURES["DEFAULT_FS_LIMITS"].clone();
        if let Some(overrides) = config["limits"].as_object() {
            for (key, n) in overrides {
                if n.is_u64() {
                    limits[key] = n.clone();
                }
            }
        }
        Self { roots, limits }
    }
    fn limit(&self, name: &str) -> u64 {
        self.limits[name].as_u64().expect("bundled FS limit")
    }
    fn root(&self, path: &str) -> FsResult<&Value> {
        self.roots
            .iter()
            .filter(|r| within(text(&r["path"]), path))
            .max_by_key(|r| text(&r["path"]).len())
            .ok_or("not-found")
    }
    fn authorize(&self, path: &str, permission: &str) -> FsResult<&Value> {
        let root = self.root(path)?;
        if !strings(&root["permissions"]).any(|p| p == permission) {
            return Err("permission-denied");
        }
        Ok(root)
    }
    fn existing<'a>(&self, state: &'a Value, path: &str, permission: &str) -> FsResult<&'a Value> {
        self.authorize(path, permission)?;
        node(state, path).ok_or("not-found")
    }
    fn has_mount(&self, path: &str) -> bool {
        self.roots.iter().any(|r| within(path, text(&r["path"])))
    }
}

fn describe(node: &Value, path: &str) -> Value {
    let mut entry = json!({"name":node["name"],"path":path,"kind":node["kind"],"modifiedAt":node["modifiedAt"]});
    if let Some(data) = node["bytes"].as_str() {
        let size = data.len() / 4 * 3 - (data.len() - data.trim_end_matches('=').len());
        entry["size"] = json!(size);
    }
    entry
}

fn stat(policy: &Policy, state: &Value, path: &str) -> FsResult {
    let file = policy.existing(state, path, "read")?;
    let mut metadata = describe(file, path);
    metadata
        .as_object_mut()
        .expect("metadata object")
        .remove("name");
    metadata["createdAt"] = file["createdAt"].clone();
    metadata["permissions"] = policy.root(path)?["permissions"].clone();
    if let Some(revision) = file.get("revision") {
        metadata["revision"] = revision.clone();
    }
    Ok(json!({"metadata":metadata}))
}

fn list(policy: &Policy, state: &Value, path: &str) -> FsResult {
    let dir = policy.existing(state, path, "list")?;
    let mut children: Vec<_> = dir["children"]
        .as_object()
        .ok_or("not-a-directory")?
        .values()
        .collect();
    // The web fixture uses insertion-ordered Maps. Its seed timestamps encode
    // initial order, and newly inserted entries carry a monotonic ordinal.
    children.sort_by_key(|child| (child["ordinal"].as_u64(), child["createdAt"].as_u64()));
    let mut entries = Vec::new();
    for child in children {
        let path = format!("{}/{}", path.trim_end_matches('/'), text(&child["name"]));
        if policy.authorize(&path, "list").is_ok() {
            entries.push(describe(child, &path));
        }
    }
    Ok(json!({"entries": entries}))
}

fn read(policy: &Policy, state: &Value, path: &str, opts: &Value) -> FsResult {
    let bytes = file_bytes(policy.existing(state, path, "read")?)?;
    let max = policy.limit("maxReadBytes");
    let number = |key: &str, default| -> FsResult<u64> {
        opts.get(key)
            .map_or(Ok(default), |v| v.as_u64().ok_or("invalid-data"))
    };
    let offset = number("offset", 0)?;
    let length = number("length", max)?;
    if length > max {
        return Err("too-large");
    }
    let start = offset.min(bytes.len() as u64) as usize;
    let end = offset.saturating_add(length).min(bytes.len() as u64) as usize;
    let chunk = &bytes[start..end];
    Ok(
        json!({"result":{"data":encode_base64(chunk),"offset":offset,"bytesRead":chunk.len(),
        "eof":end==bytes.len(),"size":bytes.len()}}),
    )
}

fn grant(policy: &Policy, path: &str, options: &Value, defaults: &[&str]) -> FsResult<Value> {
    let root = policy.root(path)?;
    let requested = options["permissions"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| defaults.iter().map(|p| json!(p)).collect());
    let permissions: Vec<_> = requested
        .into_iter()
        .filter(|p| items(&root["permissions"]).contains(p))
        .collect();
    if permissions.is_empty() {
        return Err("permission-denied");
    }
    Ok(Value::Array(permissions))
}

fn pick(policy: &Policy, state: &mut Value, route: &str, opts: &Value) -> FsResult {
    if let Some(mut scripted) = state
        .as_object_mut()
        .expect("filesystem state")
        .remove("nextPick")
    {
        if scripted == "cancelled" {
            return Err("cancelled");
        }
        for entry in scripted["entries"].as_array_mut().ok_or("invalid-data")? {
            let path = parse(text(&entry["path"]))?;
            entry["permissions"] = grant(policy, &path, entry, &[])?;
            entry["name"] = json!(split(&path).1);
            entry["path"] = json!(path);
        }
        return Ok(json!({"result":scripted}));
    }
    let mut entries = Vec::new();
    match route {
        "fs.pickSaveFile" => {
            let name = text(&opts["suggestedName"]);
            let name = parse(&format!("/{name}"))
                .ok()
                .filter(|p| !name.contains('/') && p != "/")
                .map_or_else(|| "export.bin".into(), |path| path[1..].to_owned());
            let path = format!("/downloads/{name}");
            let permissions = grant(policy, &path, opts, &["write", "create"])?;
            entries.push(json!({"path":path,"kind":"file","name":name,"permissions":permissions}));
        }
        "fs.pickDirectory" => {
            let path = "/downloads/iso";
            let mut entry = describe(node(state, path).ok_or("not-found")?, path);
            entry["permissions"] = grant(policy, path, opts, &["read", "list"])?;
            entries.push(entry);
        }
        _ => {
            for image in linux_distros() {
                let path = format!("/downloads/iso/{}", text(&image["fileName"]));
                if let Some(file) = node(state, &path) {
                    let mut entry = describe(file, &path);
                    entry["permissions"] = grant(policy, &path, opts, &["read"])?;
                    entries.push(entry);
                    if route == "fs.pickFile" {
                        break;
                    }
                }
            }
        }
    }
    Ok(json!({"result":{"entries":entries}}))
}

fn watch(c: &MockRouteContext<'_>, state: &mut Value, policy: &Policy, path: &str) -> FsResult {
    let dir = policy.existing(state, path, "watch")?["kind"] == "directory";
    let active = state["watches"]
        .as_object()
        .expect("watch table")
        .values()
        .filter(|record| record["windowId"] == c.window_id)
        .count();
    if active as u64 >= policy.limit("maxWatchCount") {
        return Err("quota-exceeded");
    }
    let id = format!("fs-watch-{}", increment(&mut state["counters"]["watch"]));
    state["watches"][&id] = json!({"windowId":c.window_id,"path":path,"recursive":dir && c.message["options"]["recursive"]==true});
    Ok(json!({"watchId":id}))
}

fn emit(
    mailbox: &Mailbox,
    policy: &Policy,
    state: &Value,
    path: &str,
    kind: &str,
    from: Option<&str>,
) {
    if policy.authorize(path, "watch").is_err()
        || from.is_some_and(|p| policy.authorize(p, "watch").is_err())
    {
        return;
    }
    let mut watches: Vec<_> = state["watches"]
        .as_object()
        .expect("watch table")
        .iter()
        .collect();
    watches.sort_by_key(|(id, _)| {
        id.trim_start_matches("fs-watch-")
            .parse::<u64>()
            .expect("issued watch id")
    });
    for (id, watch) in watches {
        let root = text(&watch["path"]);
        let covers = |target: &str| {
            target == root
                || split(target).0 == root
                || (watch["recursive"] == true && within(root, target))
        };
        if covers(path) || from.is_some_and(covers) {
            let mut change = json!({"watchId":id,"path":path,"kind":kind});
            if let Some(source) = from {
                change["fromPath"] = json!(source);
            }
            mailbox.push(
                text(&watch["windowId"]),
                json!({"type":"fs.changed","change":change}),
            );
        }
    }
}

fn dispatch(c: &MockRouteContext<'_>, state: &mut Value) -> FsResult {
    let policy = Policy::new(c.options);
    let opts = &c.message["options"];
    match c.route {
        "fs.info" => Ok(json!({"info":{"roots":policy.roots,"limits":policy.limits}})),
        "fs.pickFile" | "fs.pickFiles" | "fs.pickDirectory" | "fs.pickSaveFile" => {
            pick(&policy, state, c.route, opts)
        }
        "fs.unwatch" => {
            let id = text(&c.message["watchId"]);
            if state["watches"][id]["windowId"] == c.window_id {
                state["watches"]
                    .as_object_mut()
                    .expect("watch table")
                    .remove(id);
            }
            Ok(json!({}))
        }
        "fs.move" => mutations::move_entry(c, state, &policy),
        _ => {
            let path = parse(text(&c.message["path"]))?;
            match c.route {
                "fs.stat" => stat(&policy, state, &path),
                "fs.list" => list(&policy, state, &path),
                "fs.read" => read(&policy, state, &path, opts),
                "fs.write" => mutations::write(c, state, &policy, &path),
                "fs.mkdir" => mutations::mkdir(c, state, &policy, &path),
                "fs.remove" => mutations::remove(c, state, &policy, &path),
                _ => watch(c, state, &policy, &path),
            }
        }
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    match dispatch(c, state) {
        Ok(fields) => c.reply(fields),
        Err(error) => c.fail(error),
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["watches"]
        .as_object_mut()
        .expect("watch table")
        .retain(|_, watch| watch["windowId"] != window);
}

impl MockService {
    /// Script the next file picker once. Dismiss an FS picker with `"cancelled"`
    /// or a Hashtree picker with `"cancel"`.
    pub fn set_next_pick(&self, pick: impl Into<Value>) {
        if matches!(self.domain(), "fs" | "hashtree") {
            self.mock.lock().data["nextPick"] = pick.into();
        }
    }

    /// Inspect virtual file bytes from a host test, bypassing guest permissions.
    pub fn read_file(&self, path: &str) -> Option<Vec<u8>> {
        if self.domain() != "fs" {
            return None;
        }
        file_bytes(node(&self.mock.lock().data, &parse(path).ok()?)?).ok()
    }

    /// Replace a virtual file from a trusted host test and notify eligible watchers.
    ///
    /// ```
    /// let fs = kehto_mocks::create_mock_fs_service(Default::default());
    /// assert!(fs.write_file("/downloads/hi", b"hello"));
    /// assert_eq!(fs.read_file("/downloads/hi").unwrap(), b"hello");
    /// ```
    pub fn write_file(&self, path: &str, bytes: &[u8]) -> bool {
        if self.domain() != "fs" {
            return false;
        }
        let Ok(path) = parse(path) else {
            return false;
        };
        let mut e = self.mock.lock();
        let now = e.now_ms;
        let Ok(kind) = mutations::put(&mut e.data, &path, bytes, now) else {
            return false;
        };
        emit(
            &e.mailbox,
            &Policy::new(&e.options),
            &e.data,
            &path,
            kind,
            None,
        );
        true
    }
}
