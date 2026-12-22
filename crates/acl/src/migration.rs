use crate::{AclState, create_state};

/// Stable identifier for a host importing publisher-prefixed ACL keys.
pub const KEHTO_ACL_PUBLISHER_KEYS: &str = "KEHTO_ACL_PUBLISHER_KEYS";

/// Convert a known legacy snapshot from `pubkey:dTag:hash` to `dTag:hash`.
///
/// Collisions retain the union of the grants, either block and the largest
/// quota. Use only on stores known to contain the old format. The web
/// migration treats any key containing exactly two colons as legacy, so a
/// current identifier containing a colon would be ambiguous. Normal reads
/// never run this migration automatically.
///
/// For host-visible warnings use [`migrate_acl_state_with_report`].
#[must_use]
pub fn migrate_acl_state(state: &AclState) -> AclState {
    migrate_acl_state_with_report(state, |_| {})
}

/// Migrate as in [`migrate_acl_state`] and deliver one diagnostic per import
/// that actually converts one or more keys. The message contains no user data.
///
/// ```
/// use kehto_acl::{AclEntry, AclState, migrate_acl_state_with_report};
///
/// let mut old = AclState::default();
/// old.entries.insert("author:chat:ff00".into(), AclEntry { caps: 1, blocked: true, quota: 100 });
/// let mut warnings = Vec::new();
/// let new = migrate_acl_state_with_report(&old, |message| warnings.push(message));
/// assert_eq!(warnings.len(), 1);
/// assert!(new.entries["chat:ff00"].blocked);
/// ```
#[must_use]
pub fn migrate_acl_state_with_report(
    state: &AclState,
    report: impl FnOnce(&'static str),
) -> AclState {
    let mut next = create_state(state.default_policy);
    let mut migrated = false;
    for (key, entry) in &state.entries {
        let target = if let Some((_, rest)) = key.split_once(':')
            && rest.matches(':').count() == 1
        {
            migrated = true;
            rest
        } else {
            key
        };
        next.entries
            .entry(target.to_owned())
            .and_modify(|stored| {
                stored.caps |= entry.caps;
                stored.blocked |= entry.blocked;
                stored.quota = stored.quota.max(entry.quota);
            })
            .or_insert(*entry);
    }
    if migrated {
        report(
            "KEHTO_ACL_PUBLISHER_KEYS: save migrated dTag:hash entries instead of pubkey:dTag:hash (once per legacy import)",
        );
    }
    next
}
