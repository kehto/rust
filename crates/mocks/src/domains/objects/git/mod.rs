//! NAP-GIT draft 137 at a73bf8de. All repository effects stay in memory.

mod commit;
mod publish;
mod read;
mod store;

use crate::{FIXTURES, MockOptions, MockRouteContext, domains::increment, is_hex, store::text};
use serde_json::{Value, json};
pub use store::*;

type Reply = Result<Value, Value>;

fn error(code: &str) -> Value {
    json!({"code":code})
}

fn invalid(message: impl AsRef<str>) -> Value {
    json!({"code":"invalid-request","message":message.as_ref()})
}

/// Keep each handle, snapshot, reference and proposal collection finite.
fn require_room(collection: &Value) -> Result<(), Value> {
    let count = collection.as_array().map_or_else(
        || collection.as_object().expect("bounded Git map").len(),
        Vec::len,
    );
    (count < 1024).then_some(()).ok_or_else(|| error("busy"))
}

fn is_oid(id: &str) -> bool {
    is_hex(id, 40) && id.bytes().any(|b| b != b'0')
}

fn object_store(state: &Value) -> GitObjectStore {
    serde_json::from_value(state["store"].clone()).expect("owned Git object store")
}

fn verify(state: &Value, oid: &str) -> Result<GitStoredObject, Value> {
    if !is_oid(oid) {
        return Err(invalid("invalid oid"));
    }
    let raw = state["store"]["objects"]
        .get(oid)
        .ok_or_else(|| error("not-found"))?;
    let object: GitStoredObject =
        serde_json::from_value(raw.clone()).map_err(|_| error("integrity"))?;
    (object.kind.oid(&object.body) == oid)
        .then_some(object)
        .ok_or_else(|| error("integrity"))
}

fn commit_id<'a>(state: &Value, v: &'a Value) -> Result<&'a str, Value> {
    let id = text(v);
    if verify(state, id)?.kind != GitObjectKind::Commit {
        return Err(invalid(format!("{id} is not a commit")));
    }
    Ok(id)
}

fn check_fields(c: &MockRouteContext<'_>) -> Result<(), Value> {
    let (fields, required): (&[&str], &[&str]) = match c.route {
        "git.open" => (&["source"], &[]),
        "git.close" => (&["repository"], &[]),
        "git.refs" => (&["repository", "cursor", "limit"], &[]),
        "git.get" => (&["repository", "oid", "cursor", "limit"], &[]),
        "git.read" => (&["repository", "oid", "offset", "length"], &[]),
        "git.fetch" => (&["repository", "remote", "ref"], &[]),
        "git.createCommit" => (
            &["repository", "request"],
            &["parent", "changes", "message"],
        ),
        "git.updateRef" => (&["repository", "request"], &["ref", "expected", "oid"]),
        "git.push" => (&["repository", "request"], &["remote", "ref", "oid"]),
        _ => (
            &["repository", "request"],
            &["remote", "target", "base", "head", "title", "description"],
        ),
    };
    for key in c
        .message
        .as_object()
        .expect("recognized request envelope")
        .keys()
    {
        let field = key.as_str();
        if !matches!(field, "type" | "id") && !fields.contains(&field) {
            return Err(invalid(format!("unknown field {field}")));
        }
    }
    if !required.is_empty() {
        let request = c.message["request"]
            .as_object()
            .ok_or_else(|| invalid("request required"))?;
        for key in request.keys() {
            if !required.contains(&key.as_str()) {
                return Err(invalid(format!("unknown request field {key}")));
            }
        }
        for key in required {
            if !request.contains_key(*key) {
                return Err(invalid(format!("missing {key}")));
            }
        }
    }
    Ok(())
}

fn open(c: &MockRouteContext<'_>, state: &mut Value) -> Reply {
    if let Some(raw) = c.message.get("source") {
        let source = text(raw);
        if source.is_empty()
            || source.starts_with('/')
            || source.contains('\\')
            || source
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
        {
            return Err(invalid("invalid source"));
        }
        let scheme = source.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
        if !matches!(scheme.as_deref(), Some("https" | "nostr" | "ssh")) {
            return Err(json!({"code":"unsupported","message":"unsupported source scheme"}));
        }
    }
    require_room(&state["handles"])?;
    let handle = increment(&mut state["counters"]["handle"]);
    let repository = format!("repo-{handle}");
    state["handles"][&repository] =
        json!({"repository":repository,"windowId":c.window_id,"closed":false,"snapshots":{}});
    Ok(
        json!({"repository":repository,"objectFormat":"sha1","operations":FIXTURES["GIT_OPERATIONS"],
        "remotes":[{"remote":"remote-1","operations":["fetch","push","propose"]}]}),
    )
}

fn run(c: &MockRouteContext<'_>, state: &mut Value) -> Reply {
    check_fields(c)?;
    // Bound a single transaction independently of the repository's byte cap.
    if c.message.to_string().len() > 4 * 1024 * 1024 {
        return Err(error("too-large"));
    }
    if c.route == "git.open" {
        return open(c, state);
    }
    let repository = text(&c.message["repository"]);
    let owner = state["handles"]
        .get_mut(repository)
        .filter(|handle| handle["windowId"] == c.window_id)
        .ok_or_else(|| error("invalid-handle"))?;
    if c.route == "git.close" {
        owner["closed"] = true.into();
        owner["snapshots"] = json!({});
        return Ok(Value::Null);
    }
    if owner["closed"] == true {
        return Err(error("invalid-handle"));
    }
    let options = c.options.overrides.get("git").unwrap_or(&Value::Null);
    let request = &c.message["request"];
    match c.route {
        "git.refs" => read::refs(c, state, options),
        "git.get" => read::get(c, state, options),
        "git.read" => read::read(c.message, state, options),
        "git.createCommit" => commit::create(state, request, options),
        "git.updateRef" => publish::update_ref(state, request),
        "git.fetch" => publish::fetch(state, c.message),
        _ if options["publishPolicy"] == "deny" => Err(error("denied")),
        "git.push" => publish::push(state, request),
        _ => publish::propose(state, request),
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let id = text(&c.message["id"]);
    if id.is_empty() || c.is_pending(id) {
        return;
    }
    match run(c, state) {
        Ok(result) => c.reply(json!({"result":result})),
        Err(error) => c.reply(json!({"error":error})),
    }
}

pub(super) fn initial(state: &mut Value, options: &MockOptions) {
    if let Some(identity) = options
        .overrides
        .get("git")
        .and_then(|v| v["identity"].as_str())
    {
        let repo = seed_distro_notes_repo(Some(identity));
        state["store"] = json!(repo.store);
        state["refs"] = json!(repo.refs);
        state["remotes"]["remote-1"]["refs"] = json!(repo.refs);
    }
}

#[cfg(test)]
mod tests;
