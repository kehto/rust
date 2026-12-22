use serde_json::Value;

use crate::{AclState, create_state};

/// Stable diagnostic identifier for a host recovering a malformed web snapshot.
pub const KEHTO_ACL_WEB_RECOVERY: &str = "KEHTO_ACL_WEB_RECOVERY";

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
/// malformed entries are skipped. An array of entries uses its indices as keys.
/// This pure helper discards diagnostics. Hosts importing old stores can use
/// [`deserialize_with_report`] to detect recovery. Prefer [`try_deserialize`]
/// for policy stores where corrupt data must never widen access.
pub fn deserialize(json: &str) -> AclState {
    deserialize_with_report(json, |_| {})
}

/// Recover a web snapshot as in [`deserialize`] and tell the host when recovery
/// was necessary. The callback receives [`KEHTO_ACL_WEB_RECOVERY`] and repair
/// guidance once per affected import, without keys, values or parser details.
/// Snapshots accepted by [`try_deserialize`] produce no warning. Importing
/// never migrates publisher-prefixed keys automatically.
///
/// ```
/// use kehto_acl::{DefaultPolicy, KEHTO_ACL_WEB_RECOVERY, deserialize_with_report};
///
/// let mut warnings = Vec::new();
/// let saved = r#"{"defaultPolicy":"restrictive","entries":{"chat:ff00":{}}}"#;
/// let state = deserialize_with_report(saved, |message| warnings.push(message));
/// assert_eq!(state.default_policy, DefaultPolicy::Restrictive);
/// assert!(state.entries.is_empty());
/// assert_eq!(warnings.len(), 1);
/// assert!(warnings[0].starts_with(KEHTO_ACL_WEB_RECOVERY));
/// ```
#[must_use]
pub fn deserialize_with_report(json: &str, report: impl FnOnce(&'static str)) -> AclState {
    let (state, recovered) = read_web_snapshot(json).unwrap_or_else(|| (AclState::default(), true));
    if recovered {
        report(
            "KEHTO_ACL_WEB_RECOVERY: recovery may widen access. Restore a valid ACL snapshot and load it with try_deserialize (once per affected import)",
        );
    }
    state
}

fn read_web_snapshot(json: &str) -> Option<(AclState, bool)> {
    let Value::Object(mut raw) = serde_json::from_str(json).ok()? else {
        return None;
    };
    // Serde also accepts {"restrictive": null} for a unit variant. Only the
    // literal string is a policy in the web persistence format.
    let policy = raw.remove("defaultPolicy").filter(Value::is_string)?;
    let mut state = create_state(serde_json::from_value(policy).ok()?);
    let mut recovered = false;
    let entries = match raw.remove("entries")? {
        Value::Object(entries) => entries,
        // JavaScript Object.entries treats array indices as string keys.
        Value::Array(values) => {
            recovered = true;
            values
                .into_iter()
                .enumerate()
                .map(|(index, value)| (index.to_string(), value))
                .collect()
        }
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
        } else {
            recovered = true;
        }
    }
    Some((state, recovered))
}
