use std::collections::HashSet;

use serde_json::Value;

use crate::grants::validate_grant;
use crate::{
    PermissionError, PermissionGrant, PermissionLifetime, PermissionPolicyOptions, PermissionState,
    permission_limits,
};

const MAX_PERMISSION_DOCUMENT: usize = 2 * 1024 * 1024;

/// A validated state or an explicit `InvalidState` / `UnsupportedVersion` load failure.
pub type PermissionLoadResult = Result<PermissionState, PermissionError>;

/// Serialize only persistent grants to a version 1 document compatible with Kehto web.
///
/// Session generations and one-use tokens must remain in memory.
pub fn serialize_permissions(state: &PermissionState) -> Result<String, PermissionError> {
    const PREFIX: &str = r#"{"version":1,"grants":["#;
    const SUFFIX: &str = "]}";

    // Encode one grant at a time. A full table of long resource names can be
    // far larger than the document limit, even when every grant is valid.
    let mut document = String::from(PREFIX);
    let mut units = PREFIX.len() + SUFFIX.len();
    let durable = state
        .grants()
        .iter()
        .filter(|g| g.lifetime == PermissionLifetime::Persistent);
    for (index, grant) in durable.enumerate() {
        let item = serde_json::to_string(grant)
            .expect("grant records contain only JSON objects and strings");
        let separator = if index == 0 { "" } else { "," };
        units += separator.len() + item.encode_utf16().count();
        if units > MAX_PERMISSION_DOCUMENT {
            return Err(PermissionError::DocumentTooLarge);
        }
        document.push_str(separator);
        document.push_str(&item);
    }
    document.push_str(SUFFIX);
    Ok(document)
}

pub(crate) fn read_document(
    raw: &str,
    max: usize,
    invalid: PermissionError,
) -> Result<Value, PermissionError> {
    if raw.encode_utf16().take(max + 1).count() > max {
        return Err(invalid);
    }
    let value: Value = serde_json::from_str(raw).map_err(|_| invalid)?;
    if !value.is_object() {
        return Err(invalid);
    }
    if value["version"].as_f64() != Some(1.0) {
        return Err(PermissionError::UnsupportedVersion);
    }
    Ok(value)
}

/// Read persistent grants, rejecting the entire document if any entry is invalid.
///
/// Duplicate IDs, unregistered extension scopes, ephemeral grants and malformed
/// principal identities cannot be restored. The host chooses how to report a
/// failed load and must avoid broadening access after a failure.
pub fn deserialize_permissions(
    raw: &str,
    options: &PermissionPolicyOptions,
) -> PermissionLoadResult {
    let invalid = PermissionError::InvalidState;
    let mut document = read_document(raw, MAX_PERMISSION_DOCUMENT, invalid)?;
    let records = document["grants"].as_array_mut().ok_or(invalid)?;
    let limit = permission_limits(options).map_err(|_| invalid)?.max_grants;
    if records.len() > limit {
        return Err(invalid);
    }
    let mut seen = HashSet::new();
    let mut grants = Vec::with_capacity(records.len());
    for record in records {
        // Serde also accepts positional arrays for structs. Persisted Kehto
        // grants require object-shaped fields throughout the record.
        if !record["permission"]["scope"].is_object() || !record["principal"].is_object() {
            return Err(invalid);
        }
        let entry: PermissionGrant = serde_json::from_value(record.take()).map_err(|_| invalid)?;
        if entry.lifetime != PermissionLifetime::Persistent || !seen.insert(entry.id.clone()) {
            return Err(invalid);
        }
        grants.push(validate_grant(&entry, options).map_err(|_| invalid)?);
    }
    Ok(PermissionState::snapshot(grants))
}
