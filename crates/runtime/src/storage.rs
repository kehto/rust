//! NAP-STORAGE PR 3 at 4f4cf0c. A bare d tag never identifies a storage scope.

use crate::{
    AclStateContainer, PermissionPrincipal, PersistenceOperation, PersistenceStore, SessionEntry,
    SessionRegistry, StatePersistence, permission_principal_key,
    persistence_events::PersistenceEvents,
};
use serde_json::{Value, json};
use std::io;

// The catalog coordinate and hash are encoded as a JSON tuple. Each instance
// ID is encoded separately, so a key beginning with a reserved marker or a
// colon cannot address another namespace.
fn prefix(entry: &SessionEntry) -> Option<String> {
    let principal = entry.permission_principal.as_ref()?;
    let hash = match principal {
        PermissionPrincipal::Verified { artifact_hash, .. }
        | PermissionPrincipal::Development { artifact_hash, .. } => artifact_hash,
    };
    if hash != &entry.aggregate_hash {
        return None;
    }
    Some(format!(
        "napplet-state:{}:",
        permission_principal_key(principal).ok()?
    ))
}

/// Remove shared and per-instance data for this exact manifest and artifact.
/// Ordinary window teardown preserves storage across reloads.
pub fn cleanup_napp_state(
    entry: &SessionEntry,
    store: &mut dyn StatePersistence,
) -> io::Result<()> {
    let namespace =
        prefix(entry).ok_or_else(|| io::Error::other("missing verified storage identity"))?;
    store.clear(&namespace)
}

/// Handle one NAP-STORAGE request after the caller has checked its ACL.
/// Unknown types never receive replies. The service only trusts the supplied
/// session registry, never a caller identity or storage namespace from JSON.
pub fn handle_storage_nap(
    window_id: &str,
    message: &Value,
    sessions: &SessionRegistry,
    acl: &AclStateContainer,
    store: &mut dyn StatePersistence,
) -> Option<Value> {
    handle_storage(window_id, message, sessions, acl, store, None)
}

pub(crate) fn handle_storage(
    window_id: &str,
    message: &Value,
    sessions: &SessionRegistry,
    acl: &AclStateContainer,
    store: &mut dyn StatePersistence,
    events: Option<&PersistenceEvents>,
) -> Option<Value> {
    let kind = message["type"].as_str()?;
    if !matches!(
        kind,
        "storage.get" | "storage.set" | "storage.remove" | "storage.keys"
    ) {
        return None;
    }
    let id = message["id"].as_str().unwrap_or_default();
    let mut result = run(window_id, message, kind, sessions, acl, store, events)
        .unwrap_or_else(|error| json!({"error":error}));
    result["type"] = Value::String(format!("{kind}.result"));
    result["id"] = Value::String(id.into());
    Some(result)
}

fn run(
    window_id: &str,
    request: &Value,
    kind: &str,
    sessions: &SessionRegistry,
    acl: &AclStateContainer,
    store: &mut dyn StatePersistence,
    events: Option<&PersistenceEvents>,
) -> Result<Value, String> {
    let source = sessions
        .get_entry_by_window_id(window_id)
        .ok_or("not registered")?;
    let root = prefix(source).ok_or("missing verified storage identity")?;
    if !request["id"].is_string() {
        return Err("missing id".into());
    }
    let scope = match request.get("scope") {
        None => format!("{root}shared:"),
        Some(value) if value == "shared" => format!("{root}shared:"),
        Some(value) if value == "instance" && !source.instance_id.is_empty() => {
            if sessions.get_all_entries().into_iter().any(|other| {
                other.window_id != window_id
                    && other.instance_id == source.instance_id
                    && other.permission_principal == source.permission_principal
            }) {
                return Err("ambiguous instance identity".into());
            }
            format!("{root}instance:{}:", json!(source.instance_id))
        }
        Some(value) => {
            let label = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            return Err(format!(
                "invalid scope: {label} (expected \"shared\" or \"instance\")"
            ));
        }
    };
    const BACKEND: &str = "storage unavailable";
    if kind == "storage.keys" {
        let keys = store.keys(&scope).map_err(|_| BACKEND)?;
        let names: indexmap::IndexSet<&str> =
            keys.iter().filter_map(|s| s.strip_prefix(&scope)).collect();
        return Ok(json!({"keys":names.into_iter().collect::<Vec<_>>()}));
    }
    let name = request["key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .ok_or("missing key")?;
    let key = format!("{scope}{name}");
    let write_error = |op, error: io::Error| {
        if let Some(events) = events {
            events.report(PersistenceStore::State(key.clone()), op, &error);
        }
        BACKEND
    };
    match kind {
        "storage.get" => Ok(json!({"value":store.get(&key).map_err(|_|BACKEND)?})),
        "storage.set" => {
            let value = request["value"].as_str().ok_or("value must be a string")?;
            let quota = acl.get_state_quota(&source.identity());
            if !store
                .set_with_quota(&root, &key, value, quota)
                .map_err(|error| write_error(PersistenceOperation::Set, error))?
            {
                return Err(format!(
                    "quota exceeded: napplet state limit is {quota} bytes"
                ));
            }
            // KEHTO_STORAGE_WRITE_OK mirrors the additive web output. Consumers
            // should inspect error. The host cannot detect reads of this field.
            Ok(json!({"ok":true}))
        }
        _ => {
            store
                .remove(&key)
                .map_err(|error| write_error(PersistenceOperation::Remove, error))?;
            Ok(json!({"ok":true}))
        }
    }
}
