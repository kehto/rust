use std::collections::BTreeMap;

use crate::{CAP_ALL, CAP_NONE};

/// Default storage allocation per applet, in bytes (512 KiB).
pub const DEFAULT_QUOTA: u64 = 512 * 1024;

/// Policy for an identity with no entry in the current snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "json", serde(rename_all = "lowercase"))]
pub enum DefaultPolicy {
    /// Allow unknown identities, as in the web library's default state.
    #[default]
    Permissive,
    /// Deny unknown identities until explicitly granted access.
    Restrictive,
}

/// Principal identified by the verified applet and its exact artifact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "json", serde(rename_all = "camelCase"))]
pub struct Identity {
    /// Applet identifier from the verified manifest.
    pub d_tag: String,
    /// SHA-256 digest of the original, verified artifact bytes.
    pub hash: String,
}

impl Identity {
    /// Construct a principal from host-verified values. This does no verification.
    pub fn new(d_tag: impl Into<String>, hash: impl Into<String>) -> Self {
        Self {
            d_tag: d_tag.into(),
            hash: hash.into(),
        }
    }
}

/// A principal's stored permission mask, block flag and storage budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
pub struct AclEntry {
    /// Bitwise union of grants.
    pub caps: u32,
    /// Deny all actions while preserving the original grants.
    pub blocked: bool,
    /// Storage allowance in bytes.
    pub quota: u64,
}

/// Access-control snapshot keyed by [`to_key`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "json", serde(rename_all = "camelCase"))]
pub struct AclState {
    /// Applied only when the principal has no entry.
    pub default_policy: DefaultPolicy,
    /// Permission records in deterministic key order.
    pub entries: BTreeMap<String, AclEntry>,
}

/// Return the web ACL key `dTag:hash`. Storage namespaces have separate scoping rules.
pub fn to_key(identity: &Identity) -> String {
    format!("{}:{}", identity.d_tag, identity.hash)
}

/// Create an empty policy snapshot. [`AclState::default`] is permissive.
pub fn create_state(default_policy: DefaultPolicy) -> AclState {
    AclState {
        default_policy,
        entries: BTreeMap::new(),
    }
}

/// Check whether **any** requested bit is granted to an unblocked principal.
///
/// An unknown identity uses the state's default regardless of the mask. Only
/// pass recognized capabilities here. Validate the message type and host domain
/// grant separately, before consulting this policy.
pub fn check(state: &AclState, identity: &Identity, cap: u32) -> bool {
    match state.entries.get(&to_key(identity)) {
        Some(entry) => !entry.blocked && entry.caps & cap != 0,
        None => state.default_policy == DefaultPolicy::Permissive,
    }
}

fn update(state: &AclState, identity: &Identity, edit: impl FnOnce(&mut AclEntry)) -> AclState {
    let mut next = state.clone();
    let entry = next.entries.entry(to_key(identity)).or_insert(AclEntry {
        caps: match state.default_policy {
            DefaultPolicy::Permissive => CAP_ALL,
            DefaultPolicy::Restrictive => CAP_NONE,
        },
        blocked: false,
        quota: DEFAULT_QUOTA,
    });
    edit(entry);
    next
}

/// Return a snapshot granting all bits in `cap`. A block stays in force.
#[must_use]
pub fn grant(state: &AclState, identity: &Identity, cap: u32) -> AclState {
    update(state, identity, |entry| entry.caps |= cap)
}

/// Return a snapshot revoking the specified bits while preserving other grants.
#[must_use]
pub fn revoke(state: &AclState, identity: &Identity, cap: u32) -> AclState {
    update(state, identity, |entry| entry.caps &= !cap)
}

/// Suspend access without removing any grants or changing the quota.
#[must_use]
pub fn block(state: &AclState, identity: &Identity) -> AclState {
    update(state, identity, |entry| entry.blocked = true)
}

/// Restore access according to the principal's current grants.
#[must_use]
pub fn unblock(state: &AclState, identity: &Identity) -> AclState {
    update(state, identity, |entry| entry.blocked = false)
}

/// Set the storage allowance in bytes without deleting data or changing grants.
///
/// Hosts exchanging quotas with JavaScript should stay within its safe integer
/// range (through 9,007,199,254,740,991 bytes).
#[must_use]
pub fn set_quota(state: &AclState, identity: &Identity, bytes: u64) -> AclState {
    update(state, identity, |entry| entry.quota = bytes)
}

/// Read the principal's storage allowance, or [`DEFAULT_QUOTA`] if absent.
pub fn get_quota(state: &AclState, identity: &Identity) -> u64 {
    state
        .entries
        .get(&to_key(identity))
        .map_or(DEFAULT_QUOTA, |entry| entry.quota)
}
