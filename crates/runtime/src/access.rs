//! Imperative host access over the pure `kehto-acl` policy.

use crate::{AclPersistence, DefaultPolicy, Identity, SessionRegistry};
use kehto_acl::{AclState, RUNTIME_CAP_ALL, bits_to_capabilities, cap_to_bit, to_key};
use std::io;

mod gates;
pub use gates::*;

/// Readable view of an explicit policy record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclEntryExternal {
    /// Verified identifier and artifact digest.
    pub identity: Identity,
    /// Granted capability names, retained while blocked.
    pub capabilities: Vec<&'static str>,
    /// Suspension overrides every capability grant.
    pub blocked: bool,
    /// Shared and instance namespaces draw from this UTF-8 byte budget.
    pub state_quota: u64,
}

/// Mutable host policy container. A runtime exposes a read-only reference.
/// Use the runtime's mutation methods to cancel live work on revocation.
pub struct AclStateContainer {
    state: AclState,
    default_policy: DefaultPolicy,
    persistence: Option<Box<dyn AclPersistence>>,
    read_failed: bool,
}

/// Create a policy container pinned to the host's default for unknown identities.
///
/// ```
/// use kehto_runtime::{create_acl_state,DefaultPolicy,Identity};
/// let id = Identity::new("log","digest");
/// let mut acl = create_acl_state(None,DefaultPolicy::Restrictive);
/// acl.grant(&id,"state:read");
/// assert!(acl.check(&id,"state:read"));
/// ```
pub fn create_acl_state(
    persistence: Option<Box<dyn AclPersistence>>,
    default_policy: DefaultPolicy,
) -> AclStateContainer {
    AclStateContainer::new(default_policy, persistence)
}

impl AclStateContainer {
    pub(crate) fn restrict_on_load_failure(&mut self) {
        self.state = kehto_acl::create_state(DefaultPolicy::Restrictive);
    }
    /// Start with empty live state. Call [`Self::load`] before serving requests.
    pub fn new(
        default_policy: DefaultPolicy,
        persistence: Option<Box<dyn AclPersistence>>,
    ) -> Self {
        Self {
            state: kehto_acl::create_state(default_policy),
            default_policy,
            persistence,
            read_failed: false,
        }
    }

    fn seed(&mut self, id: &Identity) {
        if self.state.default_policy == DefaultPolicy::Permissive
            && !self.state.entries.contains_key(&to_key(id))
        {
            self.state = kehto_acl::grant(&self.state, id, RUNTIME_CAP_ALL);
        }
    }

    /// Check a known capability against an unblocked principal.
    pub fn check(&self, id: &Identity, capability: &str) -> bool {
        let bit = cap_to_bit(capability);
        bit != 0 && kehto_acl::check(&self.state, id, bit)
    }

    /// Add a capability. Returns false on an unrecognized capability.
    pub fn grant(&mut self, id: &Identity, capability: &str) -> bool {
        let bit = cap_to_bit(capability);
        if bit == 0 {
            return false;
        }
        self.seed(id);
        self.state = kehto_acl::grant(&self.state, id, bit);
        true
    }

    /// Withdraw one grant, preserving the remaining capabilities.
    pub fn revoke(&mut self, id: &Identity, capability: &str) -> bool {
        let bit = cap_to_bit(capability);
        if bit == 0 {
            return false;
        }
        self.seed(id);
        self.state = kehto_acl::revoke(&self.state, id, bit);
        true
    }

    /// Block a principal without changing its stored grants.
    pub fn block(&mut self, id: &Identity) {
        self.seed(id);
        self.state = kehto_acl::block(&self.state, id);
    }

    /// Restore access to the previously stored grants.
    pub fn unblock(&mut self, id: &Identity) {
        self.seed(id);
        self.state = kehto_acl::unblock(&self.state, id);
    }

    /// Check the block flag without interpreting the grant mask.
    pub fn is_blocked(&self, id: &Identity) -> bool {
        self.state
            .entries
            .get(&to_key(id))
            .is_some_and(|entry| entry.blocked)
    }

    /// Return the stored record for an explicitly managed identity.
    pub fn get_entry(&self, id: &Identity) -> Option<AclEntryExternal> {
        let entry = self.state.entries.get(&to_key(id))?;
        Some(AclEntryExternal {
            identity: id.clone(),
            capabilities: bits_to_capabilities(entry.caps),
            blocked: entry.blocked,
            state_quota: entry.quota,
        })
    }

    /// List all stored principals, including names containing colons.
    pub fn get_all_entries(&self) -> Vec<AclEntryExternal> {
        self.state
            .entries
            .keys()
            .filter_map(|key| {
                let (name, hash) = key.rsplit_once(':')?;
                self.get_entry(&Identity::new(name, hash))
            })
            .collect()
    }

    /// Read a principal's storage budget in bytes.
    pub fn get_state_quota(&self, id: &Identity) -> u64 {
        kehto_acl::get_quota(&self.state, id)
    }

    /// Change the live quota without modifying stored values or capabilities.
    /// The upper bound is the largest integer exactly representable on the web.
    pub fn set_state_quota(&mut self, id: &Identity, bytes: u64) -> Result<(), &'static str> {
        if bytes >= 1u64 << 53 {
            return Err("State quota must be a non-negative safe integer byte count");
        }
        self.seed(id);
        self.state = kehto_acl::set_quota(&self.state, id, bytes);
        Ok(())
    }

    /// Save a snapshot, retaining live state if the backend rejects the write.
    /// An unreadable snapshot is protected against accidental replacement.
    pub fn persist(&mut self) -> bool {
        !self.read_failed
            && self
                .persistence
                .as_mut()
                .is_none_or(|store| store.persist(&kehto_acl::serialize(&self.state)).is_ok())
    }

    /// Replace state from a valid snapshot. A damaged record never widens the
    /// configured default policy or overwrites the last valid live snapshot.
    /// A restrictive default in either the store or host takes precedence.
    pub fn load(&mut self) -> io::Result<()> {
        if let Some(store) = &mut self.persistence {
            self.read_failed = true;
            if let Some(raw) = store.load()?.filter(|data| !data.is_empty()) {
                let mut loaded = kehto_acl::try_deserialize(&raw).map_err(io::Error::other)?;
                if self.default_policy == DefaultPolicy::Restrictive {
                    loaded.default_policy = self.default_policy;
                }
                self.state = loaded;
            }
            self.read_failed = false;
        }
        Ok(())
    }

    /// Clear live state first. Return false when the saved snapshot could not be cleared.
    pub fn clear(&mut self) -> bool {
        self.state = kehto_acl::create_state(self.default_policy);
        self.read_failed = false;
        self.persistence
            .as_mut()
            .is_none_or(|store| store.persist("").is_ok())
    }
}

/// A host-visible decision without the request payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnforceResult {
    /// True when the selected host policy grants this capability.
    pub allowed: bool,
    /// Checked capability.
    pub capability: String,
    /// Stable reason for host audit logs.
    pub reason: &'static str,
}

impl EnforceResult {
    pub(crate) fn new(allowed: bool, capability: &str) -> Self {
        Self {
            allowed,
            capability: capability.into(),
            reason: if allowed {
                "allowed"
            } else {
                "capability-missing"
            },
        }
    }
}

/// Resolve the host-provided key on each call. Missing sources fail closed.
/// Use [`create_enforce_gate_with`] to supply a checker, resolver and audit hook.
pub fn create_enforce_gate<'a>(
    sessions: &'a SessionRegistry,
    acl: &'a AclStateContainer,
) -> impl Fn(&str, &str) -> EnforceResult + 'a {
    move |key, capability| {
        EnforceResult::new(
            sessions
                .get_entry(key)
                .is_some_and(|entry| acl.check(&entry.identity(), capability)),
            capability,
        )
    }
}

/// Check a source-bound NAP request by window ID. Missing sources fail closed.
/// Use [`create_nap_enforce_gate_with`] for standalone host callbacks.
pub fn create_nap_enforce_gate<'a>(
    sessions: &'a SessionRegistry,
    acl: &'a AclStateContainer,
) -> impl Fn(&str, &str) -> EnforceResult + 'a {
    move |id, capability| {
        EnforceResult::new(
            sessions
                .get_entry_by_window_id(id)
                .is_some_and(|entry| acl.check(&entry.identity(), capability)),
            capability,
        )
    }
}

/// Return the web runtime's capability-denial reason.
pub fn format_denial_reason(capability: &str) -> String {
    format!("denied: {capability}")
}
