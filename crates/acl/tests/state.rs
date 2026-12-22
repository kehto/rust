//! Low-level state transitions from @kehto/acl check, mutations and migration tests.

use kehto_acl::*;

#[test]
fn key_binds_only_the_applet_and_exact_artifact() {
    let digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(
        to_key(&Identity::new("notes", digest)),
        format!("notes:{digest}")
    );
    assert_eq!(to_key(&Identity::new("", "")), ":");
    let chat = Identity::new("chat", "ff00");
    let active = grant(
        &create_state(DefaultPolicy::Restrictive),
        &chat,
        CAP_RELAY_READ,
    );
    assert_eq!(active.entries.len(), 1);
    assert_eq!(active.entries["chat:ff00"].caps, CAP_RELAY_READ);
    assert!(!check(
        &active,
        &Identity::new("notes", "ff00"),
        CAP_RELAY_READ
    ));
    assert!(!check(
        &active,
        &Identity::new("chat", digest),
        CAP_RELAY_READ
    ));
}

#[test]
fn restrictive_grants_accumulate_and_revocation_preserves_other_bits() {
    let chat = Identity::new("chat", "ff00");
    let none = create_state(DefaultPolicy::Restrictive);
    let read = grant(&none, &chat, CAP_RELAY_READ);
    let both = grant(&read, &chat, CAP_RELAY_WRITE);
    assert!(none.entries.is_empty());
    assert!(!check(&none, &chat, CAP_RELAY_READ));
    assert!(check(&read, &chat, CAP_RELAY_READ | CAP_RELAY_WRITE));
    assert!(!check(&read, &chat, CAP_RELAY_WRITE));
    assert_eq!(
        both.entries["chat:ff00"].caps,
        CAP_RELAY_READ | CAP_RELAY_WRITE
    );
    assert_eq!(grant(&both, &chat, CAP_RELAY_WRITE), both);
    assert_eq!(revoke(&both, &chat, CAP_RELAY_WRITE), read);
    assert_eq!(revoke(&read, &chat, CAP_RELAY_WRITE), read);
    assert!(!check(
        &revoke(&both, &chat, CAP_ALL),
        &chat,
        CAP_RELAY_READ
    ));
}

#[test]
fn changes_during_a_block_take_effect_only_when_unblocked() {
    let chat = Identity::new("chat", "ff00");
    let notes = Identity::new("notes", "ab12");
    let empty = create_state(DefaultPolicy::Restrictive);
    let read = grant(&empty, &chat, CAP_RELAY_READ);
    let blocked = block(&read, &chat);
    let granted = grant(&blocked, &chat, CAP_RELAY_WRITE);
    let reduced = revoke(&granted, &chat, CAP_RELAY_READ);
    let active = unblock(&reduced, &chat);
    assert!(!check(&blocked, &chat, CAP_ALL));
    assert!(!check(&granted, &chat, CAP_RELAY_WRITE));
    assert!(!check(&reduced, &chat, CAP_RELAY_WRITE));
    assert!(check(&active, &chat, CAP_RELAY_WRITE));
    assert!(!check(&active, &chat, CAP_RELAY_READ));
    assert!(!check(&active, &notes, CAP_RELAY_WRITE));
    assert_eq!(block(&blocked, &chat), blocked);
    assert_eq!(unblock(&active, &chat), active);
    assert_eq!(unblock(&blocked, &chat), read);
}

#[test]
fn permissive_entries_start_with_the_ten_bit_web_acl_mask() {
    let chat = Identity::new("chat", "ff00");
    let notes = Identity::new("notes", "ab12");
    let empty = AclState::default();
    let blocked = block(&empty, &chat);
    assert_eq!(empty.default_policy, DefaultPolicy::Permissive);
    // The fallback is a policy decision independent of the requested mask.
    assert!(check(&empty, &chat, CAP_NONE));
    assert!(!check(
        &grant(&empty, &chat, CAP_RELAY_READ),
        &chat,
        CAP_NONE
    ));
    assert!(check(&empty, &chat, cap_to_bit(CAP_MEDIA_CONTROL)));
    assert_eq!(blocked.entries["chat:ff00"].caps, CAP_ALL);
    assert!(check(&blocked, &notes, CAP_RELAY_READ));
    assert!(!check(&blocked, &chat, CAP_RELAY_READ));
    let reduced = revoke(&empty, &chat, CAP_RELAY_WRITE);
    assert!(check(&reduced, &chat, CAP_RELAY_READ));
    assert!(!check(&reduced, &chat, CAP_RELAY_WRITE));
    assert!(!check(&reduced, &chat, cap_to_bit(CAP_MEDIA_CONTROL)));
    let runtime_entry = grant(&empty, &chat, RUNTIME_CAP_ALL);
    assert!(check(&runtime_entry, &chat, cap_to_bit(CAP_MEDIA_CONTROL)));
}

#[test]
fn quotas_remain_separate_from_permissions_and_blocks() {
    let chat = Identity::new("chat", "ff00");
    let other = Identity::new("notes", "ab12");
    let empty = create_state(DefaultPolicy::Restrictive);
    let read = grant(&empty, &chat, CAP_STATE_READ);
    let enlarged = set_quota(&read, &chat, 1_048_576);
    let frozen = set_quota(&block(&enlarged, &chat), &chat, 0);
    assert_eq!(get_quota(&empty, &chat), 524_288);
    assert_eq!(get_quota(&read, &chat), DEFAULT_QUOTA);
    assert_eq!(get_quota(&enlarged, &chat), 1_048_576);
    assert_eq!(get_quota(&frozen, &chat), 0);
    assert_eq!(get_quota(&frozen, &other), DEFAULT_QUOTA);
    assert!(!check(&frozen, &chat, CAP_STATE_READ));
    assert!(check(&unblock(&frozen, &chat), &chat, CAP_STATE_READ));
}

#[test]
fn explicit_import_merges_grants_blocks_and_quotas_and_warns_once() {
    let mut old = create_state(DefaultPolicy::Restrictive);
    for (key, caps, blocked, quota) in [
        ("pk1:chat:ff00", 1, false, 100),
        ("pk2:chat:ff00", 2, true, 200),
        ("pk3:chat:ff00", 4, false, 150),
        ("chat:ff00", 2, false, 175),
        ("notes:ab12", 33, false, DEFAULT_QUOTA),
        ("opaque", 0, true, 0),
        ("a:b:c:d", 0, true, 0),
    ] {
        old.entries.insert(
            key.into(),
            AclEntry {
                caps,
                blocked,
                quota,
            },
        );
    }
    let mut warnings = Vec::new();
    let new = migrate_acl_state_with_report(&old, |message| warnings.push(message));
    assert_eq!(new.default_policy, DefaultPolicy::Restrictive);
    assert_eq!(new.entries.len(), 4);
    assert_eq!(
        new.entries["chat:ff00"],
        AclEntry {
            caps: 7,
            blocked: true,
            quota: 200
        }
    );
    for key in ["notes:ab12", "opaque", "a:b:c:d"] {
        assert_eq!(new.entries[key], old.entries[key]);
    }
    assert!(old.entries.contains_key("pk1:chat:ff00"));
    assert!(!new.entries.contains_key("pk1:chat:ff00"));
    assert_eq!(migrate_acl_state(&old), new);
    assert_eq!(migrate_acl_state(&new), new);
    assert_eq!(
        migrate_acl_state_with_report(&new, |message| warnings.push(message)),
        new
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with(KEHTO_ACL_PUBLISHER_KEYS));
    assert!(warnings[0].contains("save migrated dTag:hash"));
    assert!(warnings[0].contains("once per legacy import"));
    assert!(!warnings[0].contains("chat"));
    assert!(!warnings[0].contains("ff00"));
}
