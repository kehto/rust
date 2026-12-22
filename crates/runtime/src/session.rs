//! Host-attested source bindings. Never deserialize a session from the wire.

use indexmap::IndexMap;
use kehto_acl::Identity;
use kehto_firewall::PermissionPrincipal;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// One registration, including the case where a window ID is reused. Keep the
/// token next to the bound transport and compare it before delivering replies.
#[derive(Clone, Debug)]
pub struct SessionToken(Arc<str>);

impl SessionToken {
    pub(crate) fn inactive(window_id: &str) -> Self {
        Self(Arc::from(window_id))
    }
    /// Return the internal window ID, which is not an INC endpoint identifier.
    pub fn window_id(&self) -> &str {
        &self.0
    }
}

impl PartialEq for SessionToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SessionToken {}

impl Hash for SessionToken {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

/// A host-created record of the verified document. Registration consumes the
/// entry, and the registry only lends immutable references to live entries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionEntry {
    /// Internal transport address.
    pub window_id: String,
    /// Host metadata only. NIP-5D sessions leave this empty.
    pub pubkey: String,
    /// Host-side origin metadata. This never establishes authority.
    pub origin: String,
    /// Host-defined applet type.
    pub applet_type: String,
    /// Signed manifest's name, or the host's verified identifier for an unnamed manifest.
    pub d_tag: String,
    /// Digest of the verified artifact before injection.
    pub aggregate_hash: String,
    /// Registration timestamp in milliseconds, used for the startup budget.
    pub registered_at: u64,
    /// Stable, host-selected storage slot for the calling instance.
    pub instance_id: String,
    /// Verified catalog principal, required for storage and scoped permissions.
    pub permission_principal: Option<PermissionPrincipal>,
    /// Exact host exposure. Omission permits the built-in routes of a standalone runtime.
    pub domains: Option<BTreeSet<String>>,
}

impl SessionEntry {
    /// Create an entry after the host verifies the source. Use
    /// [`Self::with_domains`] to pin the exposed surface on a web projection.
    pub fn new(
        window_id: impl Into<String>,
        d_tag: impl Into<String>,
        aggregate_hash: impl Into<String>,
    ) -> Self {
        let window_id = window_id.into();
        Self {
            instance_id: window_id.clone(),
            window_id,
            pubkey: String::new(),
            origin: String::new(),
            applet_type: String::new(),
            d_tag: d_tag.into(),
            aggregate_hash: aggregate_hash.into(),
            registered_at: std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_millis() as u64,
            permission_principal: None,
            domains: None,
        }
    }

    /// Set the host's stable instance identifier for per-window storage.
    #[must_use]
    pub fn with_instance_id(mut self, id: impl Into<String>) -> Self {
        self.instance_id = id.into();
        self
    }

    /// Bind the catalog coordinate, including publisher and kind for replaceable
    /// manifests or signed event ID for snapshots. A bare name is insufficient.
    #[must_use]
    pub fn with_manifest_key(mut self, key: impl Into<String>) -> Self {
        self.permission_principal = Some(PermissionPrincipal::Verified {
            manifest_key: key.into(),
            artifact_hash: self.aggregate_hash.clone(),
        });
        self
    }

    /// Pin exactly the domains this document can see. An empty set grants none.
    #[must_use]
    pub fn with_domains(mut self, domains: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.domains = Some(domains.into_iter().map(Into::into).collect());
        self
    }

    /// Check the immutable snapshot of the host's exposed domains.
    pub fn allows_domain(&self, domain: &str) -> bool {
        self.domains
            .as_ref()
            .is_none_or(|domains| domains.contains(domain))
    }

    /// Derive the ACL identity from host metadata, never from a wire claim.
    pub fn identity(&self) -> Identity {
        Identity::new(&self.d_tag, &self.aggregate_hash)
    }
}

/// Pending update to a verified applet. Hosts decide whether to register the new build.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingUpdate {
    /// Source registration whose build is changing.
    pub window_id: String,
    /// Build currently approved by the host.
    pub old_hash: String,
    /// Candidate replacement digest.
    pub new_hash: String,
}

/// Window ID callback for changes to pending updates.
pub type PendingUpdateNotifier = Box<dyn FnMut(&str) + Send>;

/// Bidirectional source index with no transport authority of its own.
#[derive(Default)]
pub struct SessionRegistry {
    windows: IndexMap<String, (SessionEntry, SessionToken)>,
    keys: BTreeMap<String, String>,
    pending: BTreeMap<String, PendingUpdate>,
    notify: Option<PendingUpdateNotifier>,
}

/// Create an empty registry. Use the runtime registration methods when
/// services, subscriptions and permission lifetimes are attached.
///
/// ```
/// use kehto_runtime::{create_session_registry, SessionEntry};
/// let mut registry = create_session_registry();
/// let token = registry.register(SessionEntry::new("tab", "chat", "hash"));
/// assert!(registry.is_current(&token));
/// registry.unregister("tab");
/// assert!(!registry.is_current(&token));
/// ```
pub fn create_session_registry() -> SessionRegistry {
    SessionRegistry::default()
}

impl SessionRegistry {
    /// Attach the host callback for explicit pending-update changes.
    pub fn set_notifier(&mut self, notify: PendingUpdateNotifier) {
        self.notify = Some(notify);
    }

    /// Install a fresh registration. Each call creates an opaque token that
    /// cannot alias any previous live token, including one from another runtime.
    pub fn register(&mut self, entry: SessionEntry) -> SessionToken {
        let id = entry.window_id.clone();
        let token = SessionToken(Arc::from(id.as_str()));
        self.unregister(&id);
        self.keys.insert(entry.pubkey.clone(), id.clone());
        self.windows.insert(id, (entry, token.clone()));
        token
    }

    /// Remove only mappings still owned by this window.
    pub fn unregister(&mut self, window_id: &str) -> Option<SessionEntry> {
        self.pending.remove(window_id);
        let (entry, _) = self.windows.shift_remove(window_id)?;
        if self
            .keys
            .get(&entry.pubkey)
            .is_some_and(|id| id == window_id)
        {
            self.keys.remove(&entry.pubkey);
        }
        Some(entry)
    }

    /// Return the token currently bound to this window.
    pub fn token(&self, window_id: &str) -> Option<SessionToken> {
        self.windows.get(window_id).map(|(_, token)| token.clone())
    }

    /// Test a transport's saved registration token.
    pub fn is_current(&self, token: &SessionToken) -> bool {
        self.windows
            .get(token.window_id())
            .is_some_and(|(_, current)| current == token)
    }

    /// Read a live entry by its trusted window ID.
    pub fn get_entry_by_window_id(&self, window_id: &str) -> Option<&SessionEntry> {
        self.windows.get(window_id).map(|(entry, _)| entry)
    }

    /// Return metadata attached to this window. A NIP-5D session reports an empty key.
    pub fn get_pubkey(&self, window_id: &str) -> Option<&str> {
        self.get_entry_by_window_id(window_id)
            .map(|entry| entry.pubkey.as_str())
    }

    /// Resolve a host public key to the most recently registered matching window.
    pub fn get_window_id(&self, pubkey: &str) -> Option<&str> {
        self.keys.get(pubkey).map(String::as_str)
    }

    /// Return the entry indexed by the host's public key.
    pub fn get_entry(&self, pubkey: &str) -> Option<&SessionEntry> {
        self.get_entry_by_window_id(self.get_window_id(pubkey)?)
    }

    /// Return an unambiguous owner of a name. Never use a name as an INC address.
    pub fn get_window_id_by_d_tag(&self, d_tag: &str) -> Option<&str> {
        let mut matches = self
            .windows
            .values()
            .filter(|(entry, _)| entry.d_tag == d_tag);
        let (entry, _) = matches.next()?;
        matches.next().is_none().then_some(entry.window_id.as_str())
    }

    /// Return true while the source has a registration.
    pub fn is_registered(&self, window_id: &str) -> bool {
        self.windows.contains_key(window_id)
    }

    /// List current sessions in registration order.
    pub fn get_all_entries(&self) -> Vec<&SessionEntry> {
        self.windows.values().map(|(entry, _)| entry).collect()
    }

    /// Read the stable instance ID even for empty-pubkey NIP-5D sessions.
    pub fn get_instance_id(&self, window_id: &str) -> Option<&str> {
        self.get_entry_by_window_id(window_id)
            .map(|entry| entry.instance_id.as_str())
    }

    /// Store the proposed update and notify the host.
    pub fn set_pending_update(&mut self, update: PendingUpdate) {
        let window_id = update.window_id.clone();
        self.pending.insert(window_id.clone(), update);
        if let Some(notify) = &mut self.notify {
            notify(&window_id);
        }
    }

    /// Inspect a pending update.
    pub fn get_pending_update(&self, window_id: &str) -> Option<&PendingUpdate> {
        self.pending.get(window_id)
    }

    /// Forget a pending update and notify the host.
    pub fn clear_pending_update(&mut self, window_id: &str) {
        self.pending.remove(window_id);
        if let Some(notify) = &mut self.notify {
            notify(window_id);
        }
    }

    /// Invalidate all registrations and forget pending updates.
    pub fn clear(&mut self) {
        self.windows.clear();
        self.keys.clear();
        self.pending.clear();
    }
}
