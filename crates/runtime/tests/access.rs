//! Web-compatible ACL gates, policy snapshots and verification caches.

use kehto_runtime::*;
use serde_json::{Value, json};
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Record(Arc<Mutex<Option<String>>>);
impl Record {
    fn seed(&self, raw: impl Into<String>) {
        *self.0.lock().unwrap() = Some(raw.into());
    }
    fn value(&self) -> String {
        self.0.lock().unwrap().clone().unwrap()
    }
    fn backend(&self) -> Option<Box<dyn SnapshotPersistence>> {
        Some(Box::new(self.clone()))
    }
}

impl SnapshotPersistence for Record {
    fn load(&mut self) -> io::Result<Option<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn persist(&mut self, data: &str) -> io::Result<()> {
        self.seed(data);
        Ok(())
    }
}

struct ReadOnly;
impl SnapshotPersistence for ReadOnly {
    fn load(&mut self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn persist(&mut self, _: &str) -> io::Result<()> {
        Err(io::Error::other("write denied"))
    }
}

#[test]
fn first_permissive_mutation_seeds_the_complete_runtime_mask() {
    let store = Record::default();
    let mut acl = create_acl_state(store.backend(), DefaultPolicy::Permissive);
    let source = Identity::new("kind:carrier:feed", "e".repeat(64));
    acl.load().unwrap();
    assert!(acl.get_entry(&source).is_none());
    assert!(acl.revoke(&source, "relay:read"));
    let record = acl.get_entry(&source).unwrap();
    let complete: Vec<_> = ALL_CAPABILITIES
        .iter()
        .copied()
        .filter(|cap| *cap != "relay:read")
        .collect();
    assert_eq!(record.capabilities, complete);
    assert!(!acl.check(&source, "unknown:cap"));
    assert!(acl.set_state_quota(&source, 1 << 53).is_err());
    acl.set_state_quota(&source, 2_048).unwrap();
    acl.block(&source);
    assert!(acl.persist());
    let saved: Value = serde_json::from_str(&store.value()).unwrap();
    assert_eq!(saved["defaultPolicy"], "permissive");
    assert_eq!(
        saved["entries"][format!("kind:carrier:feed:{}", "e".repeat(64))]["quota"],
        2048
    );
    let mut loaded = AclStateContainer::new(DefaultPolicy::Restrictive, store.backend());
    loaded.load().unwrap();
    let rows = loaded.get_all_entries();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].identity, source);
    assert_eq!(rows[0].state_quota, 2048);
    assert!(rows[0].blocked);
    assert!(!loaded.check(&Identity::new("other", "digest"), "theme:read"));
    loaded.unblock(&source);
    assert!(loaded.check(&source, "theme:read"));
    assert!(!loaded.check(&source, "relay:read"));
    assert!(loaded.persist());
    let mut restarted = create_acl_state(store.backend(), DefaultPolicy::Permissive);
    restarted.load().unwrap();
    assert!(!restarted.check(&Identity::new("other", "digest"), "theme:read"));
    store.seed("{corrupt");
    assert!(restarted.load().is_err());
    assert!(restarted.check(&source, "theme:read"));
    assert!(!restarted.persist());
    assert_eq!(store.value(), "{corrupt");
    assert!(restarted.clear());
    assert_eq!(store.value(), "");
    assert!(restarted.get_all_entries().is_empty());
}

#[test]
fn gates_lookup_identity_by_host_registration_or_window() {
    let mut sessions = create_session_registry();
    let mut entry = SessionEntry::new("window", "notes", "a".repeat(64));
    entry.pubkey = "b".repeat(64);
    let mut acl = create_acl_state(Some(Box::new(ReadOnly)), DefaultPolicy::Restrictive);
    acl.grant(&entry.identity(), "theme:read");
    sessions.register(entry.clone());
    {
        let enforce = create_enforce_gate(&sessions, &acl);
        let nap = create_nap_enforce_gate(&sessions, &acl);
        let allowed = enforce(&entry.pubkey, "theme:read");
        assert!(allowed.allowed);
        assert_eq!(allowed.reason, "allowed");
        assert_eq!(allowed, nap("window", "theme:read"));
        let missing = nap("unregistered", "theme:read");
        assert_eq!(missing, enforce("window", "theme:read"));
        assert_eq!(missing.reason, "capability-missing");
        assert!(!missing.allowed);
        assert_eq!(
            format_denial_reason(&missing.capability),
            "denied: theme:read"
        );
    }
    assert!(!acl.persist());
    assert!(acl.check(&entry.identity(), "theme:read"));
    assert!(!acl.clear());
    assert!(!acl.check(&entry.identity(), "theme:read"));
}

// Compare the fields observed by @kehto/runtime's standalone onAclCheck
// hook. Only these synthetic test envelopes are copied in full.
fn record_checks(events: &mut Vec<Value>) -> AclCheckHook<'_> {
    Box::new(|event| {
        let mut record = json!({
            "identity": {
                "pubkey":event.identity.pubkey,
                "dTag":event.identity.d_tag,
                "hash":event.identity.hash
            },
            "capability":event.capability,
            "decision":event.decision,
            "reason":event.reason
        });
        if let Some(message) = event.message {
            record["message"] = message.clone();
        }
        events.push(record);
    })
}

#[test]
fn standalone_key_gate_audits_every_check_and_uses_the_hosts_current_policy() {
    let mut events = Vec::new();
    let mut remaining_reads = 1;
    let request = json!(["REQ", "id", {}]);
    {
        let mut gate = create_enforce_gate_with(EnforceConfig {
            resolve_identity: Box::new(|key| {
                (key == "reader").then(|| Identity::new("feed", "ab12"))
            }),
            check_acl: Box::new(|key, tag, hash, capability| {
                if (key, tag, hash, capability) == ("reader", "feed", "ab12", "relay:read")
                    && remaining_reads > 0
                {
                    remaining_reads -= 1;
                    return true;
                }
                false
            }),
            on_acl_check: Some(record_checks(&mut events)),
        });
        let first = gate("reader", "relay:read", Some(&request));
        assert!(first.allowed);
        assert_eq!(first.reason, "allowed");
        let second = gate("reader", "relay:read", None);
        assert!(!second.allowed);
        assert_eq!(second.reason, "capability-missing");
        assert!(!gate("gone", "relay:read", None).allowed);
    }
    assert_eq!(remaining_reads, 0);
    let identity = json!({"pubkey":"reader","dTag":"feed","hash":"ab12"});
    assert_eq!(
        events,
        [
            json!({"identity":identity,"capability":"relay:read","decision":"allow","message":request,"reason":"allowed"}),
            json!({"identity":identity,"capability":"relay:read","decision":"deny","reason":"capability-missing"}),
            json!({"identity":{"pubkey":"gone","dTag":"","hash":""},"capability":"relay:read","decision":"deny","reason":"capability-missing"}),
        ]
    );
}

#[test]
fn standalone_nap_gate_rechecks_the_bound_build_and_ignores_payload_identity() {
    use std::cell::RefCell;

    let live = RefCell::new(create_session_registry());
    let first = SessionEntry::new("A", "feed", "ab12");
    let mut policy = create_acl_state(None, DefaultPolicy::Restrictive);
    assert!(policy.grant(&first.identity(), "theme:read"));
    live.borrow_mut().register(first);
    let request = json!({"type":"theme.get","id":"t1"});
    let spoof =
        json!({"type":"theme.get","id":"t2","windowId":"A","pubkey":"forged","hash":"ab12"});
    let mut events = Vec::new();
    {
        let mut gate = create_nap_enforce_gate_with(NapEnforceConfig {
            resolve_identity_by_window_id: Box::new(|id| {
                live.borrow()
                    .get_entry_by_window_id(id)
                    .map(SessionEntry::identity)
            }),
            check_acl: Box::new(|pubkey, tag, hash, cap| {
                assert!(pubkey.is_empty());
                policy.check(&Identity::new(tag, hash), cap)
            }),
            on_acl_check: Some(record_checks(&mut events)),
        });
        assert!(gate("A", "theme:read", Some(&request)).allowed);
        live.borrow_mut()
            .register(SessionEntry::new("A", "feed", "cd34"));
        assert!(!gate("A", "theme:read", Some(&spoof)).allowed);
        live.borrow_mut().unregister("A");
        assert!(!gate("A", "theme:read", None).allowed);
    }
    assert_eq!(
        events,
        [
            json!({"identity":{"pubkey":"","dTag":"feed","hash":"ab12"},"capability":"theme:read","decision":"allow","message":request,"reason":"allowed"}),
            json!({"identity":{"pubkey":"","dTag":"feed","hash":"cd34"},"capability":"theme:read","decision":"deny","message":spoof,"reason":"capability-missing"}),
            json!({"identity":{"pubkey":"","dTag":"","hash":""},"capability":"theme:read","decision":"deny","reason":"capability-missing"}),
        ]
    );
}

#[test]
fn only_an_explicit_standalone_checker_can_admit_an_unresolved_identity() {
    let sessions = create_session_registry();
    let policy = create_acl_state(None, DefaultPolicy::Permissive);
    let cap = "theme:read";
    let mut by_key = create_enforce_gate_with(EnforceConfig {
        check_acl: Box::new(|key, tag, hash, cap| {
            (key, tag, hash, cap) == ("gone", "", "", "theme:read")
        }),
        resolve_identity: Box::new(|_| None),
        on_acl_check: None,
    });
    let mut by_window = create_nap_enforce_gate_with(NapEnforceConfig {
        check_acl: Box::new(|key, tag, hash, cap| {
            (key, tag, hash, cap) == ("", "", "", "theme:read")
        }),
        resolve_identity_by_window_id: Box::new(|_| None),
        on_acl_check: None,
    });
    assert!(by_key("gone", cap, None).allowed);
    assert!(by_window("gone", cap, None).allowed);
    assert!(!create_enforce_gate(&sessions, &policy)("gone", cap).allowed);
    assert!(!create_nap_enforce_gate(&sessions, &policy)("gone", cap).allowed);
}

#[test]
fn unkeyed_records_never_grant_access_and_backend_failure_preserves_live_policy() {
    struct Offline;
    impl SnapshotPersistence for Offline {
        fn load(&mut self) -> io::Result<Option<String>> {
            Err(io::Error::other("host store offline"))
        }

        fn persist(&mut self, _: &str) -> io::Result<()> {
            panic!("an unreadable snapshot must be preserved")
        }
    }

    let store = Record::default();
    store.seed(r#"{"defaultPolicy":"restrictive","entries":{"feed":{"caps":1,"blocked":false,"quota":0}}}"#);
    let mut restored = create_acl_state(store.backend(), DefaultPolicy::Restrictive);
    restored.load().unwrap();
    let id = Identity::new("feed", "ab12");
    assert!(restored.get_all_entries().is_empty());
    assert!(!restored.check(&id, "relay:read"));

    let mut live = create_acl_state(Some(Box::new(Offline)), DefaultPolicy::Restrictive);
    assert!(live.grant(&id, "theme:read"));
    assert!(live.load().is_err());
    assert!(live.check(&id, "theme:read"));
    assert!(!live.check(&id, "relay:read"));
    assert!(!live.persist());
}

#[test]
fn invalid_snapshots_fail_closed_and_never_appear_in_diagnostics() {
    let acl = Record::default();
    acl.seed("secret acl");
    let manifests = Record::default();
    manifests.seed("secret catalog");
    let reports = Arc::new(Mutex::new(Vec::new()));
    let log = reports.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        acl_persistence: acl.backend(),
        manifest_persistence: manifests.backend(),
        on_warning: Some(Box::new(move |text| {
            log.lock().unwrap().push(text.to_owned())
        })),
        ..Default::default()
    });
    let reports = reports.lock().unwrap();
    assert_eq!(reports.len(), 2);
    assert!(reports[0].contains("KEHTO_ACL_LOAD"));
    assert!(reports[1].contains("KEHTO_MANIFEST_CACHE"));
    assert!(!reports.iter().any(|text| text.contains("secret")));
    assert!(!runtime.check_acl(&Identity::new("feed", "hash"), "state:read"));
    assert!(!runtime.persist_acl());
    runtime.destroy();
    assert_eq!(acl.value(), "secret acl");
}

#[test]
fn catalog_round_trips_web_pairs_but_never_persists_verification_memos() {
    let store = Record::default();
    let mut cache = create_manifest_cache(store.backend());
    create_manifest_cache(None).clear().unwrap();
    cache.load().unwrap();
    let publisher = "a".repeat(64);
    let hash = "b".repeat(64);
    let entry = ManifestCacheEntry {
        pubkey: publisher.clone(),
        d_tag: "notes:home".into(),
        aggregate_hash: hash.clone(),
        requires: vec!["theme".into()],
        verified_at: 1234,
    };
    cache.set(entry.clone()).unwrap();
    let checked = VerificationCacheEntry {
        aggregate_hash: hash.clone(),
        verified_at: 1234,
        valid: false,
    };
    cache.set_verification("event", checked.clone());
    assert!(cache.has_verification("event"));
    assert_eq!(cache.get_verification("event"), Some(&checked));
    cache.persist().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&store.value()).unwrap(),
        json!([[
            format!("{publisher}:notes:home"),
            {"pubkey":publisher,"dTag":"notes:home","aggregateHash":hash,"verifiedAt":1234,"requires":["theme"]}
        ]])
    );
    let mut restored = create_manifest_cache(store.backend());
    restored.load().unwrap();
    assert_eq!(restored.get(&publisher, "notes:home"), Some(&entry));
    assert!(restored.has(&publisher, "notes:home", &hash));
    assert!(!restored.has(&publisher, "notes:home", "wrong"));
    assert_eq!(restored.get_requires(&publisher, "notes:home"), ["theme"]);
    assert!(!restored.has_verification("event"));
    restored.remove(&publisher, "notes:home").unwrap();
    assert!(restored.get_requires(&publisher, "notes:home").is_empty());
    assert_eq!(store.value(), "[]");
    store.seed(json!([["untrusted", entry]]).to_string());
    assert!(restored.load().is_err());
    assert!(restored.get(&publisher, "notes:home").is_none());
    cache.clear().unwrap();
    assert!(!cache.has_verification("event"));
    assert_eq!(store.value(), "");
    let mut readonly = create_manifest_cache(Some(Box::new(ReadOnly)));
    assert!(readonly.set(entry).is_err());
    assert!(readonly.has(&publisher, "notes:home", &hash));
    assert!(readonly.clear().is_err());
    assert!(!readonly.has(&publisher, "notes:home", &hash));
}
