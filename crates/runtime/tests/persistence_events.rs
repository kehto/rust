//! Host diagnostics are separate from NAP-STORAGE PR 3 at 4f4cf0c.

use kehto_runtime::{
    PersistenceErrorObserver, PersistenceOperation, PersistenceStore, Runtime, RuntimeAdapter,
    SessionEntry, SnapshotPersistence, StatePersistence, permission_principal_key,
};
use serde_json::json;
use std::io;
use std::sync::{Arc, Mutex};

struct Offline;

impl SnapshotPersistence for Offline {
    fn load(&mut self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn persist(&mut self, _: &str) -> io::Result<()> {
        Err(io::Error::other("snapshot offline"))
    }
}

impl StatePersistence for Offline {
    fn get(&self, _: &str) -> io::Result<Option<String>> {
        Err(io::Error::other("get failed"))
    }
    fn keys(&self, _: &str) -> io::Result<Vec<String>> {
        Err(io::Error::other("list failed"))
    }
    fn set(&mut self, _: &str, _: &str) -> io::Result<()> {
        panic!("bypassed the provider's atomic write")
    }
    fn set_with_quota(&mut self, _: &str, _: &str, _: &str, bytes: u64) -> io::Result<bool> {
        if bytes == 0 {
            return Ok(false);
        }
        Err(io::Error::other("private write error"))
    }
    fn remove(&mut self, _: &str) -> io::Result<()> {
        Err(io::Error::other("private remove error"))
    }
}

type Faults = Arc<Mutex<Vec<(PersistenceStore, PersistenceOperation, String)>>>;

fn record(log: &Faults) -> PersistenceErrorObserver {
    let log = log.clone();
    Arc::new(move |key, op, error| {
        log.lock().unwrap().push((key, op, error.to_string()));
    })
}

#[test]
fn state_writes_keep_scoped_keys_and_errors_host_only() {
    let mut runtime = Runtime::new(RuntimeAdapter {
        state_persistence: Box::new(Offline),
        ..Default::default()
    });
    let log = Faults::default();
    runtime.observe_persist_errors(record(&log));
    let source = SessionEntry::new("tab", "feed", "d".repeat(64))
        .with_manifest_key(format!("nip5d:35129:{}:feed", "a".repeat(64)))
        .with_domains(["storage"]);
    let identity = source.identity();
    let principal =
        permission_principal_key(source.permission_principal.as_ref().unwrap()).unwrap();
    let token = runtime.register_session(source);
    for action in ["get", "keys", "set", "remove"] {
        let message = json!({
            "type":format!("storage.{action}"),"scope":"instance",
            "id":"c3","key":"theme","value":"light"
        });
        let result = runtime.handle_bound_message(&token, &message);
        assert_eq!(
            result[0].message,
            json!({"type":format!("storage.{action}.result"),"id":"c3","error":"storage unavailable"})
        );
    }
    runtime.set_state_quota(&identity, 0).unwrap();
    let denied = runtime.handle_bound_message(
        &token,
        &json!({"type":"storage.set","id":"b2","key":"theme","value":"light"}),
    );
    assert!(
        denied[0].message["error"]
            .as_str()
            .unwrap()
            .contains("quota exceeded")
    );
    let key = PersistenceStore::State(format!("napplet-state:{principal}:instance:\"tab\":theme"));
    assert_eq!(
        *log.lock().unwrap(),
        [
            (
                key.clone(),
                PersistenceOperation::Set,
                "private write error".into()
            ),
            (
                key,
                PersistenceOperation::Remove,
                "private remove error".into()
            ),
        ]
    );
    assert_eq!(json!(PersistenceOperation::Set), "set");
    assert_eq!(json!(PersistenceOperation::Remove), "remove");
}

#[test]
fn observer_failure_does_not_interrupt_other_callbacks_or_shutdown() {
    let mut runtime = Runtime::new(RuntimeAdapter {
        acl_persistence: Some(Box::new(Offline)),
        manifest_persistence: Some(Box::new(Offline)),
        ..Default::default()
    });
    let host = Faults::default();
    let worker = Faults::default();
    runtime.observe_persist_errors(record(&host));
    runtime.observe_persist_errors(Arc::new(|_, _, _| panic!("disposed UI")));
    runtime.observe_persist_errors(record(&worker));
    assert!(!runtime.persist_acl());
    assert_eq!(
        runtime.manifest_cache.clear().unwrap_err().to_string(),
        "snapshot offline"
    );
    runtime.destroy();
    runtime.destroy();
    let expected = [
        (PersistenceStore::Acl, PersistenceOperation::Set),
        (PersistenceStore::Manifest, PersistenceOperation::Remove),
        (PersistenceStore::Manifest, PersistenceOperation::Set),
        (PersistenceStore::Acl, PersistenceOperation::Set),
    ]
    .map(|(store, op)| (store, op, "snapshot offline".into()));
    assert_eq!(*host.lock().unwrap(), expected);
    assert_eq!(*worker.lock().unwrap(), expected);
}
