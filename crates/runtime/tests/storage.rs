//! NAP-STORAGE PR 3 at 4f4cf0c, including its cross-publisher isolation rule.

use kehto_runtime::{
    AclStateContainer, DefaultPolicy, MemoryStorage, SessionEntry, SessionRegistry,
    StatePersistence, cleanup_napp_state, create_acl_state, handle_storage_nap,
};
use serde_json::{Value, json};
use std::io;

fn session(window: &str, publisher: &str) -> SessionEntry {
    SessionEntry::new(window, "feed", "d".repeat(64))
        .with_manifest_key(format!("nip5d:35129:{}:feed", publisher.repeat(64)))
}

#[derive(Default)]
struct Host {
    sessions: SessionRegistry,
    storage: MemoryStorage,
    acl: Option<AclStateContainer>,
}

impl Host {
    fn request(&mut self, window: &str, msg: Value) -> Value {
        let acl = self
            .acl
            .get_or_insert_with(|| create_acl_state(None, DefaultPolicy::Permissive));
        handle_storage_nap(window, &msg, &self.sessions, acl, &mut self.storage).unwrap()
    }
}

#[test]
fn shared_and_instance_scope_can_never_alias_even_with_reserved_markers() {
    let mut host = Host::default();
    let source = session("one", "a").with_instance_id("one:2");
    host.sessions.register(source.clone());
    host.sessions.register(session("two", "a"));
    host.sessions.register(session("other", "b"));
    let key = "@i/one:2:draft";
    let set = json!({"type":"storage.set","id":"b2","key":key,"value":"light"});
    let get = json!({"type":"storage.get","id":"a1","key":key});
    let keys = json!({"type":"storage.keys","id":"d4"});
    assert_eq!(
        host.request("one", set),
        json!({"type":"storage.set.result","id":"b2","ok":true})
    );
    assert_eq!(host.request("two", get.clone())["value"], "light");
    assert_eq!(host.request("other", get.clone())["value"], Value::Null);
    let set_private =
        json!({"type":"storage.set","id":"b3","key":"draft","value":"dark","scope":"instance"});
    let read_private = json!({"type":"storage.get","id":"a2","key":"draft","scope":"instance"});
    assert_eq!(host.request("one", set_private)["ok"], true);
    assert_eq!(
        host.request("two", read_private.clone())["value"],
        Value::Null
    );
    assert_eq!(host.request("one", keys)["keys"], json!([key]));
    assert_eq!(
        host.request(
            "one",
            json!({"type":"storage.keys","id":"d5","scope":"instance"})
        )["keys"],
        json!(["draft"])
    );
    host.sessions.unregister("one");
    host.sessions
        .register(session("remounted", "a").with_instance_id("one:2"));
    assert_eq!(
        host.request("remounted", read_private.clone())["value"],
        "dark"
    );
    assert_eq!(
        host.request(
            "two",
            json!({"type":"storage.remove","id":"c3","key":key,"scope":"shared"})
        )["ok"],
        true
    );
    assert_eq!(host.request("two", get)["value"], Value::Null);
    cleanup_napp_state(&source, &mut host.storage).unwrap();
    assert_eq!(
        host.request("remounted", read_private)["value"],
        Value::Null
    );
}

#[test]
fn invalid_scopes_and_unverified_owners_never_open_a_namespace() {
    let mut host = Host::default();
    let get = json!({"type":"storage.get","id":"a1","key":"theme"});
    assert_eq!(host.request("a", get.clone())["error"], "not registered");
    host.sessions
        .register(SessionEntry::new("a", "feed", "d".repeat(64)));
    assert_eq!(
        host.request("a", get.clone())["error"],
        "missing verified storage identity"
    );
    host.sessions
        .register(session("a", "a").with_manifest_key("feed"));
    assert_eq!(
        host.request("a", get.clone())["error"],
        "missing verified storage identity"
    );
    let mut wrong = session("a", "b");
    wrong.aggregate_hash = "c".repeat(64);
    host.sessions.register(wrong);
    assert_eq!(
        host.request("a", get.clone())["error"],
        "missing verified storage identity"
    );
    host.sessions.register(session("a", "a"));
    host.sessions
        .register(session("b", "a").with_instance_id("a"));
    let request = |scope: Value| json!({"type":"storage.get","id":"k1","scope":scope,"key":"name"});
    assert_eq!(
        host.request("a", request(json!("instance")))["error"],
        "ambiguous instance identity"
    );
    assert_eq!(
        host.request("a", request(json!("other")))["error"],
        "invalid scope: other (expected \"shared\" or \"instance\")"
    );
    assert!(host.request("a", request(json!(null)))["error"].is_string());
    assert_eq!(
        host.request("a", json!({"type":"storage.get","id":"x"}))["error"],
        "missing key"
    );
    assert_eq!(
        host.request("a", json!({"type":"storage.get"}))["error"],
        "missing id"
    );
    assert_eq!(
        host.request(
            "a",
            json!({"type":"storage.set","id":"b","key":"theme","value":false})
        )["error"],
        "value must be a string"
    );
    assert!(
        handle_storage_nap(
            "a",
            &json!({"type":"storage.clear"}),
            &host.sessions,
            host.acl.as_ref().unwrap(),
            &mut host.storage
        )
        .is_none()
    );
}

#[test]
fn quota_counts_utf8_bytes_and_excludes_only_the_exact_overwritten_key() {
    let mut host = Host::default();
    let source = session("one", "a");
    host.sessions.register(source.clone());
    let mut set = json!({"type":"storage.set","id":"b2","key":"theme","value":"☃"});
    assert_eq!(host.request("one", set.clone())["ok"], true);
    let size = host.storage.calculate_bytes("", "").unwrap();
    assert_eq!(size, host.storage.keys("").unwrap()[0].len() as u64 + 3);
    host.acl
        .as_mut()
        .unwrap()
        .set_state_quota(&source.identity(), size)
        .unwrap();
    assert_eq!(host.request("one", set.clone())["ok"], true);
    set["value"] = json!("💡");
    assert_eq!(
        host.request("one", set.clone())["error"],
        format!("quota exceeded: napplet state limit is {size} bytes")
    );
    set["scope"] = json!("instance");
    assert!(host.request("one", set)["error"].is_string());
    assert_eq!(
        host.request("one", json!({"type":"storage.get","id":"b","key":"theme"}))["value"],
        "☃"
    );
}

struct External(MemoryStorage);
impl StatePersistence for External {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        self.0.get(key)
    }
    fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        self.0.set(key, value)
    }
    fn remove(&mut self, key: &str) -> io::Result<()> {
        self.0.remove(key)
    }
    fn keys(&self, prefix: &str) -> io::Result<Vec<String>> {
        self.0.keys(prefix)
    }
}

#[test]
fn default_adapter_helpers_preserve_the_old_value_on_denial() {
    let mut store = External(MemoryStorage::default());
    store.set("a", "😀").unwrap();
    store.set("b", "d").unwrap();
    assert_eq!(store.calculate_bytes("", "a").unwrap(), 2);
    assert!(!store.set_with_quota("", "a", "aa", 4).unwrap());
    assert_eq!(store.get("a").unwrap().unwrap(), "😀");
    assert!(store.set_with_quota("", "a", "z", 4).unwrap());
    store.clear("a").unwrap();
    assert_eq!(store.keys("").unwrap(), ["b"]);
}

#[test]
fn partial_backends_cannot_delete_a_foreign_namespace_during_cleanup() {
    struct BroadScan(MemoryStorage);
    impl StatePersistence for BroadScan {
        fn keys(&self, _: &str) -> io::Result<Vec<String>> {
            self.0.keys("")
        }
        fn get(&self, key: &str) -> io::Result<Option<String>> {
            self.0.get(key)
        }
        fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
            self.0.set(key, value)
        }
        fn remove(&mut self, key: &str) -> io::Result<()> {
            self.0.remove(key)
        }
    }
    let mut store = BroadScan(MemoryStorage::default());
    store.set("a:first", "own").unwrap();
    store.set("b:other", "foreign").unwrap();
    store.clear("a:").unwrap();
    assert_eq!(store.keys("").unwrap(), ["b:other"]);
}

#[test]
fn snapshots_capture_owned_values_and_restore_shared_clones_in_order() {
    let store = MemoryStorage::default();
    let mut clone = store.clone();
    let seed = vec![("b".into(), "dark".into()), ("a".into(), "blue".into())];
    store.replace(seed.clone());
    let saved = clone.snapshot();
    assert_eq!(saved, seed);
    clone.set("b", "light").unwrap();
    assert_ne!(saved, store.snapshot());
    store.replace(saved);
    assert_eq!(clone.snapshot(), seed);
    clone.replace([]);
    assert!(store.snapshot().is_empty());
}

#[test]
fn cleanup_rejects_an_unauthenticated_storage_owner() {
    let source = SessionEntry::new("w", "name", "hash");
    let mut storage = MemoryStorage::default();
    storage.set("other", "unrelated").unwrap();
    assert!(cleanup_napp_state(&source, &mut storage).is_err());
    assert_eq!(storage.get("other").unwrap().as_deref(), Some("unrelated"));
}

#[test]
fn backend_failures_remain_private_and_never_look_like_success() {
    // Enumerating keys and reading existing values can fail separately
    // from the final write when a shared store goes offline.
    struct Offline {
        fault: &'static str,
    }

    impl Offline {
        fn attempt<T>(&self, action: &str, value: T) -> io::Result<T> {
            if self.fault == action {
                Err(io::Error::other("private database path"))
            } else {
                Ok(value)
            }
        }
    }

    impl StatePersistence for Offline {
        fn keys(&self, prefix: &str) -> io::Result<Vec<String>> {
            self.attempt("list", vec![format!("{prefix}another")])
        }
        fn get(&self, _: &str) -> io::Result<Option<String>> {
            self.attempt("read", Some("stored".into()))
        }
        fn set(&mut self, _: &str, _: &str) -> io::Result<()> {
            self.attempt("write", ())
        }
        fn remove(&mut self, _: &str) -> io::Result<()> {
            self.attempt("remove", ())
        }
    }

    let mut sessions = SessionRegistry::default();
    let source = session("source", "a");
    sessions.register(source.clone());
    let acl = create_acl_state(None, DefaultPolicy::Permissive);
    for (kind, fault) in [
        ("keys", "list"),
        ("get", "read"),
        ("set", "list"),
        ("set", "read"),
        ("set", "write"),
        ("remove", "remove"),
    ] {
        let mut store = Offline { fault };
        let request =
            json!({"type":format!("storage.{kind}"),"id":"x","key":"pref","value":"dark"});
        let reply = handle_storage_nap("source", &request, &sessions, &acl, &mut store);
        assert_eq!(
            reply,
            Some(json!({
                "type":format!("storage.{kind}.result"),"id":"x","error":"storage unavailable"
            })),
            "{kind} / {fault}"
        );
    }
    for fault in ["list", "remove"] {
        let mut store = Offline { fault };
        assert!(cleanup_napp_state(&source, &mut store).is_err());
        assert!(handle_storage_nap("source", &Value::Null, &sessions, &acl, &mut store).is_none());
    }
}
