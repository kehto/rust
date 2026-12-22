//! Storage-backed ACL and manifest snapshots use the same record shapes as the web host.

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
