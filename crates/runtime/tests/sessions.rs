//! Registration identity, pending updates and replacement boundaries.

use kehto_runtime::{
    Identity, PendingUpdate, PermissionPrincipal, SessionEntry, create_session_registry,
};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[test]
fn the_same_window_never_reuses_a_registration_token() {
    let mut registry = create_session_registry();
    let mut other = create_session_registry();
    let entry = SessionEntry::new("one", "chat", "bytes")
        .with_domains(["storage", "theme"])
        .with_manifest_key("nip5d:35129:publisher:chat")
        .with_instance_id("slot");
    assert_eq!(entry.identity(), Identity::new("chat", "bytes"));
    assert_eq!(
        entry.permission_principal,
        Some(PermissionPrincipal::Verified {
            manifest_key: "nip5d:35129:publisher:chat".into(),
            artifact_hash: "bytes".into()
        })
    );
    assert!(entry.allows_domain("theme"));
    assert!(!entry.allows_domain("relay"));
    let first = registry.register(entry.clone());
    let remote = other.register(entry.clone());
    let second = registry.register(entry);
    assert_eq!(
        HashSet::from([first.clone(), remote.clone(), second.clone()]).len(),
        3
    );
    assert!(!registry.is_current(&first));
    assert!(!registry.is_current(&remote));
    assert_eq!(registry.token("one"), Some(second.clone()));
    assert_eq!(registry.get_instance_id("one"), Some("slot"));
    assert_eq!(registry.get_pubkey("one"), Some(""));
    assert_eq!(registry.get_entry("").unwrap().window_id, "one");
    registry.clear();
    assert!(!registry.is_registered("one"));
    assert!(!registry.is_current(&second));
}

#[test]
fn reverse_index_preserves_another_sessions_mapping_and_rejects_ambiguous_names() {
    let mut registry = create_session_registry();
    registry.register(SessionEntry::new("one", "feed", "before"));
    registry.register(SessionEntry::new("two", "feed", "after"));
    assert_eq!(registry.get_window_id_by_d_tag("feed"), None);
    assert_eq!(registry.get_window_id_by_d_tag("one"), None);
    assert_eq!(registry.get_all_entries()[0].window_id, "one");
    registry.unregister("one");
    assert_eq!(registry.get_window_id_by_d_tag("feed"), Some("two"));
    assert_eq!(registry.get_window_id(""), Some("two"));
    let mut replacement = SessionEntry::new("two", "news", "latest");
    replacement.pubkey = "host-tag".into();
    registry.register(replacement);
    assert_eq!(registry.get_entry(""), None);
    assert_eq!(registry.get_pubkey("two"), Some("host-tag"));
    registry.unregister("two");
    assert_eq!(registry.get_window_id("host-tag"), None);
}

#[test]
fn replacement_clears_a_pending_update_without_replaying_its_notification() {
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let log = notifications.clone();
    let mut registry = create_session_registry();
    registry.set_notifier(Box::new(move |id| log.lock().unwrap().push(id.to_owned())));
    let update = PendingUpdate {
        window_id: "one".into(),
        old_hash: "a".into(),
        new_hash: "b".into(),
    };
    registry.register(SessionEntry::new("one", "feed", "a"));
    registry.set_pending_update(update.clone());
    assert_eq!(registry.get_pending_update("one"), Some(&update));
    registry.clear_pending_update("one");
    registry.set_pending_update(update);
    registry.register(SessionEntry::new("one", "feed", "b"));
    assert!(registry.get_pending_update("one").is_none());
    assert_eq!(*notifications.lock().unwrap(), ["one", "one", "one"]);
}
