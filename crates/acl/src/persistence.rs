use serde_json::Value;

use crate::{AclState, create_state};

/// Serialize the snapshot in the web ACL format, sorting keys deterministically.
pub fn serialize(state: &AclState) -> String {
    // All map keys are strings and all leaf values are JSON primitives.
    serde_json::to_string(state).expect("ACL values always fit the JSON data model")
}

/// Read a complete ACL snapshot, rejecting malformed records without replacing
/// the caller's policy. Host applications can keep the previous state on error.
///
/// ```
/// use kehto_acl::{AclState, DefaultPolicy, try_deserialize};
///
/// let saved = r#"{"defaultPolicy":"restrictive","entries":{}}"#;
/// let state: AclState = try_deserialize(saved)?;
/// assert_eq!(state.default_policy, DefaultPolicy::Restrictive);
/// # Ok::<(), serde_json::Error>(())
/// ```
pub fn try_deserialize(json: &str) -> Result<AclState, serde_json::Error> {
    let raw: Value = serde_json::from_str(json)?;
    // Derived struct deserializers also accept positional arrays. A stored
    // ACL must use named fields so an array cannot stand in for a grant.
    if !raw["defaultPolicy"].is_string() {
        return Err(serde::de::Error::custom("expected a policy name"));
    }
    if raw["entries"]
        .as_object()
        .is_some_and(|entries| entries.values().any(|entry| !entry.is_object()))
    {
        return Err(serde::de::Error::custom("expected ACL objects"));
    }
    serde_json::from_value(raw)
}

/// Match the web library's permissive recovery behavior for saved ACLs.
///
/// An invalid root or null record yields an empty **permissive** state. Other
/// malformed entries are skipped. Prefer [`try_deserialize`] for policy stores
/// where corrupt data must never widen access. Migration is always explicit.
pub fn deserialize(json: &str) -> AclState {
    read_web_snapshot(json).unwrap_or_default()
}

fn read_web_snapshot(json: &str) -> Option<AclState> {
    let Value::Object(mut raw) = serde_json::from_str(json).ok()? else {
        return None;
    };
    // Serde also accepts {"restrictive": null} for a unit variant. Only the
    // literal string is a policy in the web persistence format.
    let policy = raw.remove("defaultPolicy").filter(Value::is_string)?;
    let mut state = create_state(serde_json::from_value(policy).ok()?);
    let entries = match raw.remove("entries")? {
        Value::Object(entries) => entries,
        // JavaScript Object.entries treats array indices as string keys.
        Value::Array(values) => values
            .into_iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => return None,
    };
    for (key, value) in entries {
        if value.is_null() {
            return None;
        }
        if value.is_object()
            && let Ok(entry) = serde_json::from_value(value)
        {
            state.entries.insert(key, entry);
        }
    }
    Some(state)
}
