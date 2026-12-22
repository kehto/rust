use kehto_runtime::{
    DefaultPolicy, MemoryStorage, SessionEntry, create_acl_state, create_session_registry,
    handle_storage_nap,
};
use serde_json::{Value, json};

use super::{trace, verified};

// NAP-STORAGE PR 3 @ 4f4cf0c, Identity Scope. The pinned web implementation
// uses dTag + artifactHash alone. Preserve the observed difference explicitly
// until both projects isolate root and snapshot manifests by verified key.
#[test]
fn the_same_bytes_in_distinct_signed_manifests_get_separate_storage() {
    let [registration, write, read]: [Value; 3] = trace("storageScope");
    let mut sessions = create_session_registry();
    let acl = create_acl_state(None, DefaultPolicy::Permissive);
    let mut store = MemoryStorage::default();
    let root = verified("root");
    let snapshot = verified(registration["artifact"].as_str().unwrap());

    assert_eq!(root.artifact_hash(), snapshot.artifact_hash());
    assert_eq!(root.d_tag(), snapshot.d_tag());
    assert_ne!(root.catalog_id(), snapshot.catalog_id());
    for (window, app) in [("root", root), ("snapshot", snapshot)] {
        sessions.register(
            SessionEntry::new(window, app.d_tag(), app.artifact_hash())
                .with_domains(["relay", "storage"])
                .with_manifest_key(app.catalog_id()),
        );
    }

    let mut send = |id, message| handle_storage_nap(id, message, &sessions, &acl, &mut store);
    assert_eq!(
        send("root", &write["message"]).unwrap(),
        write["sent"][0]["message"]
    );
    let own = send("root", &read["message"]).unwrap();
    assert_eq!(own["value"], "root");
    assert_eq!(
        read["sent"][0]["message"]["value"], "root",
        "revisit web delta"
    );
    let isolated = send("snapshot", &read["message"]).unwrap();
    assert_eq!(
        isolated,
        json!({"type":"storage.get.result","id":read["message"]["id"],"value":null})
    );
}
