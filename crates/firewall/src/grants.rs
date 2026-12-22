use std::collections::HashSet;
use std::sync::Arc;

use crate::scopes::valid_text;
use crate::{
    PermissionError, PermissionGrant, PermissionLifetime, PermissionPolicyOptions,
    PermissionPrincipal, normalize_requirement,
};

/// Default number of submitted requirements per operation.
pub const MAX_PERMISSION_REQUIREMENTS: usize = 128;
/// Upper bound for the host's requirement budget.
pub const MAX_PERMISSION_REQUIREMENTS_CEILING: usize = 1024;
/// Default grant table size.
pub const MAX_PERMISSION_GRANTS: usize = 2048;
/// Hard ceiling on grant table capacity, including persistent grants.
pub const MAX_PERMISSION_GRANTS_CEILING: usize = 16_384;
/// Default share of the table per napplet across artifact versions.
pub const MAX_PERMISSION_GRANTS_PER_PRINCIPAL: usize = 512;

/// Validated bounds for approval policy and fair grant admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionLimits {
    /// Maximum explicit requirements on one operation.
    pub max_requirements: usize,
    /// Total number of grants the policy can hold.
    pub max_grants: usize,
    /// Per-napplet capacity after clamping to the global limit.
    pub max_grants_per_principal: usize,
}

fn bound(
    value: Option<usize>,
    default: usize,
    ceiling: usize,
    name: &'static str,
) -> Result<usize, PermissionError> {
    let n = value.unwrap_or(default);
    if !(1..=ceiling).contains(&n) {
        return Err(PermissionError::InvalidLimit { name, ceiling });
    }
    Ok(n)
}

/// Resolve host limits, rejecting values outside the supported ranges.
///
/// ```
/// use kehto_firewall::{permission_limits, PermissionPolicyOptions};
/// let options = PermissionPolicyOptions { max_grants: Some(12), ..Default::default() };
/// assert_eq!(permission_limits(&options)?.max_grants_per_principal, 12);
/// # Ok::<(), kehto_firewall::PermissionError>(())
/// ```
pub fn permission_limits(
    options: &PermissionPolicyOptions,
) -> Result<PermissionLimits, PermissionError> {
    let max_grants = bound(
        options.max_grants,
        MAX_PERMISSION_GRANTS,
        MAX_PERMISSION_GRANTS_CEILING,
        "maxGrants",
    )?;
    let share = bound(
        options.max_grants_per_principal,
        MAX_PERMISSION_GRANTS_PER_PRINCIPAL,
        MAX_PERMISSION_GRANTS_CEILING,
        "maxGrantsPerPrincipal",
    )?;
    Ok(PermissionLimits {
        max_requirements: bound(
            options.max_requirements,
            MAX_PERMISSION_REQUIREMENTS,
            MAX_PERMISSION_REQUIREMENTS_CEILING,
            "maxRequirements",
        )?,
        max_grants,
        max_grants_per_principal: share.min(max_grants),
    })
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn manifest(value: &str) -> bool {
    let mut parts = value.splitn(4, ':');
    if parts.next() != Some("nip5d") {
        return false;
    }
    match (parts.next(), parts.next(), parts.next()) {
        (Some("35129"), Some(key), Some(tag)) => {
            digest(key) && !tag.is_empty() && !tag.contains(['\u{2028}', '\u{2029}'])
        }
        (Some("15129" | "5129"), Some(key), None) => digest(key),
        _ => false,
    }
}

pub(crate) fn validate_principal(principal: &PermissionPrincipal) -> Result<(), PermissionError> {
    let (name, hash, verified) = match principal {
        PermissionPrincipal::Verified {
            manifest_key,
            artifact_hash,
        } => (manifest_key, artifact_hash, true),
        PermissionPrincipal::Development {
            target,
            artifact_hash,
        } => (target, artifact_hash, false),
    };
    if !digest(hash) {
        return Err(PermissionError::InvalidArtifact);
    }
    if !valid_text(name, 4096) || (verified && !manifest(name)) {
        return Err(PermissionError::InvalidPrincipal);
    }
    Ok(())
}

/// Build the web-compatible key for a host principal, including its artifact hash.
///
/// Verification of the manifest signature and artifact bytes belongs to the host.
pub fn permission_principal_key(
    principal: &PermissionPrincipal,
) -> Result<String, PermissionError> {
    validate_principal(principal)?;
    let fields = match principal {
        PermissionPrincipal::Verified {
            manifest_key,
            artifact_hash,
        } => ["verified", manifest_key, artifact_hash],
        PermissionPrincipal::Development {
            target,
            artifact_hash,
        } => ["development", target, artifact_hash],
    };
    Ok(serde_json::json!(fields).to_string())
}

/// Immutable, validated grants in insertion order.
///
/// Clone a state cheaply to preserve a snapshot. Use [`crate::serialize_permissions`]
/// to persist only durable decisions.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PermissionState {
    grants: Arc<[PermissionGrant]>,
}

impl PermissionState {
    pub(crate) fn snapshot(grants: Vec<PermissionGrant>) -> Self {
        Self {
            grants: grants.into(),
        }
    }

    /// Borrow the grants for inspection, oldest first.
    pub fn grants(&self) -> &[PermissionGrant] {
        &self.grants
    }

    /// Keep a subset of grants, for example when retiring a session generation.
    pub fn retain(&self, mut predicate: impl FnMut(&PermissionGrant) -> bool) -> Self {
        let grants = self
            .grants
            .iter()
            .filter(|grant| predicate(grant))
            .cloned()
            .collect();
        Self::snapshot(grants)
    }
}

/// Create a policy with no grants. Uncovered requests ask for approval.
pub fn create_permission_state() -> PermissionState {
    PermissionState::default()
}

pub(crate) fn validate_grant(
    grant: &PermissionGrant,
    options: &PermissionPolicyOptions,
) -> Result<PermissionGrant, PermissionError> {
    if !valid_text(&grant.id, 256) {
        return Err(PermissionError::InvalidGrant);
    }
    validate_principal(&grant.principal)?;
    let permission = normalize_requirement(&grant.permission, options)?;
    match grant.lifetime {
        PermissionLifetime::Persistent => {
            if !matches!(grant.principal, PermissionPrincipal::Verified { .. })
                || grant.session_id.is_some()
                || grant.request_id.is_some()
            {
                return Err(PermissionError::InvalidPersistentGrant);
            }
        }
        lifetime => {
            if !grant
                .session_id
                .as_deref()
                .is_some_and(|id| valid_text(id, 256))
            {
                return Err(PermissionError::InvalidSession);
            }
            if lifetime == PermissionLifetime::Session && grant.request_id.is_some() {
                return Err(PermissionError::UnexpectedRequest);
            }
            if lifetime == PermissionLifetime::Once
                && !grant
                    .request_id
                    .as_deref()
                    .is_some_and(|id| valid_text(id, 256))
            {
                return Err(PermissionError::MissingRequest);
            }
        }
    }
    Ok(PermissionGrant {
        permission,
        ..grant.clone()
    })
}

/// Add a grant or replace the grant with the same host-generated ID.
///
/// This operation enforces the global table size. For automatic session
/// eviction and a per-napplet share, use [`crate::admit_permission_grants`].
pub fn put_permission_grant(
    state: &PermissionState,
    grant: &PermissionGrant,
    options: &PermissionPolicyOptions,
) -> Result<PermissionState, PermissionError> {
    let entry = validate_grant(grant, options)?;
    let limit = permission_limits(options)?.max_grants;
    let mut grants: Vec<_> = state
        .grants
        .iter()
        .filter(|g| g.id != entry.id)
        .cloned()
        .collect();
    if grants.len() >= limit {
        return Err(PermissionError::GrantLimitExceeded);
    }
    grants.push(entry);
    Ok(PermissionState::snapshot(grants))
}

/// Remove one grant by ID. The runtime cancels any work that relied on it.
pub fn revoke_permission_grant(state: &PermissionState, id: &str) -> PermissionState {
    state.retain(|grant| grant.id != id)
}

pub(crate) fn remove_consumed(state: &PermissionState, ids: &[String]) -> PermissionState {
    let used: HashSet<_> = ids.iter().collect();
    let consumed = |grant: &PermissionGrant| {
        grant.lifetime == PermissionLifetime::Once && used.contains(&grant.id)
    };
    if state.grants().iter().any(consumed) {
        state.retain(|grant| !consumed(grant))
    } else {
        state.clone()
    }
}
