//! Persistent applet data, host snapshots and transaction failures.

use super::support::artifact;
use kehto_shell::{
    ACL_STORAGE_KEY, DefaultPolicy, FileStorage, MANIFEST_STORAGE_KEY, ManifestCacheEntry,
    MemoryStorage, OriginIdentity, Runtime, ShellAdapter, StorageLike, adapt_hooks,
    create_shell_bridge,
};
use serde_json::json;
use std::fs;
use std::thread;
use tempfile::tempdir;

#[test]
fn shared_and_instance_storage_survive_a_runtime_restart_with_forged_ids_ignored() {
    let dir = tempdir().unwrap();
    let doc = artifact("empty");
    let identity = OriginIdentity::from(&doc).identity();
    let restart = || {
        let options = ShellAdapter {
            acl_default_policy: DefaultPolicy::Restrictive,
            ..Default::default()
        };
        let storage = FileStorage::open(dir.path()).unwrap();
        create_shell_bridge(Runtime::new(adapt_hooks(options, storage)))
    };
    let mut bridge = restart();
    assert!(bridge.runtime_mut().grant(&identity, "state:read"));
    assert!(bridge.runtime_mut().grant(&identity, "state:write"));
    bridge
        .runtime_mut()
        .manifest_cache
        .set(ManifestCacheEntry {
            pubkey: doc.pubkey().into(),
            d_tag: doc.d_tag().into(),
            aggregate_hash: doc.artifact_hash().into(),
            verified_at: 1_700_000_000_000,
            requires: doc.manifest().requires.clone(),
        })
        .unwrap();
    let a = bridge
        .prepare_instance("old", "desk", &doc, ["storage"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(a));
    for (scope, value) in [("instance", "private text"), ("shared", "shared text")] {
        let request = json!({"type":"storage.set","key":ACL_STORAGE_KEY,"value":value,"scope":scope,"id":"write","windowId":"x","instanceId":"other"});
        assert_eq!(
            bridge.handle_message(a, &request)[0].message,
            // Kehto Web includes an additive ok field on successful writes.
            json!({"type":"storage.set.result","id":"write","ok":true})
        );
    }
    drop(bridge);

    let mut bridge = restart();
    assert!(bridge.runtime().check_acl(&identity, "state:read"));
    assert!(
        bridge
            .runtime()
            .manifest_cache
            .has(doc.pubkey(), doc.d_tag(), doc.artifact_hash())
    );
    let b = bridge
        .prepare_instance("new", "desk", &doc, ["storage"])
        .unwrap()
        .frame_id;
    let c = bridge
        .prepare_instance("other", "other", &doc, ["storage"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(b));
    assert!(bridge.accept_hello(c));
    let get = json!({"type":"storage.get","id":"get","key":ACL_STORAGE_KEY,"scope":"instance","instanceId":"desk"});
    assert_eq!(
        bridge.handle_message(b, &get)[0].message["value"],
        "private text"
    );
    assert_eq!(
        bridge.handle_message(c, &get)[0].message["value"],
        serde_json::Value::Null
    );
    let shared = json!({"type":"storage.get","id":"get","key":ACL_STORAGE_KEY});
    assert_eq!(
        bridge.handle_message(c, &shared)[0].message["value"],
        "shared text"
    );
}

#[test]
fn host_snapshot_hooks_remain_separate_from_each_other_and_scoped_state() {
    let custom = MemoryStorage::default();
    let base = MemoryStorage::default();
    let mut hooks = adapt_hooks(ShellAdapter::default(), custom.clone());
    hooks.manifest_persistence = None;
    let mut hooks = adapt_hooks(hooks, base.clone());
    let acl = hooks.acl_persistence.as_mut().unwrap();
    let manifest = hooks.manifest_persistence.as_mut().unwrap();
    acl.persist("policy").unwrap();
    manifest.persist("manifest").unwrap();
    assert_eq!(acl.load().unwrap().as_deref(), Some("policy"));
    assert_eq!(manifest.load().unwrap().as_deref(), Some("manifest"));
    assert_eq!(base.keys("").unwrap(), [MANIFEST_STORAGE_KEY]);
    assert_eq!(custom.keys("").unwrap(), [ACL_STORAGE_KEY]);
    manifest.persist("").unwrap();
    assert!(base.keys("").unwrap().is_empty());
    assert_eq!(acl.load().unwrap().as_deref(), Some("policy"));
}

#[test]
fn file_transactions_preserve_key_order_and_check_aggregate_utf8_bytes_atomically() {
    let dir = tempdir().unwrap();
    let mut db = FileStorage::open(dir.path()).unwrap();
    let mut b = db.clone();
    assert!(FileStorage::open(dir.path()).is_err());
    db.set("a:z", "ä").unwrap();
    db.set("a:x", "💧").unwrap();
    db.set("b:z", "other").unwrap();
    assert_eq!(db.keys("a:").unwrap(), ["a:z", "a:x"]);
    assert_eq!(db.calculate_bytes("a:", "").unwrap(), 12);
    assert_eq!(db.calculate_bytes("a:", "a:x").unwrap(), 5);
    assert!(!b.set_with_quota("a:", "a:x", "12345", 12).unwrap());
    assert_eq!(db.get("a:x").unwrap().as_deref(), Some("💧"));
    assert!(b.set_with_quota("a:", "a:x", "123", 12).unwrap());
    assert_eq!(db.calculate_bytes("a:", "").unwrap(), 11);
    db.remove("a:z").unwrap();
    db.remove("a:z").unwrap();
    db.clear("a:").unwrap();
    assert_eq!(b.keys("").unwrap(), ["b:z"]);
    let mut a = db.clone();
    let left = thread::spawn(move || a.set_with_quota("x:", "x:a", "ok", 5).unwrap());
    let right = thread::spawn(move || b.set_with_quota("x:", "x:b", "ok", 5).unwrap());
    assert_ne!(left.join().unwrap(), right.join().unwrap());
    let live_keys = db.keys("").unwrap();
    assert_eq!(live_keys.len(), 2);
    drop(db);
    let reopened = FileStorage::open(dir.path()).unwrap();
    assert_eq!(reopened.keys("").unwrap(), live_keys);
}

#[test]
fn invalid_snapshots_and_failed_writes_do_not_silently_reset_authority() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("kehto.json");
    fs::write(&file, b"{bad").unwrap();
    assert!(FileStorage::open(dir.path()).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{bad");
    fs::remove_file(&file).unwrap();
    let mut db = FileStorage::open(dir.path()).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(db.set("a", "refuse").is_err());
    assert_eq!(db.get("a").unwrap(), None);
    drop(db);
    assert!(FileStorage::open(dir.path()).is_err());
}
