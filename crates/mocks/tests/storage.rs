//! The adapter preserves host scopes, UTF-8 byte charges and web seed behavior.
use kehto_mocks::*;
use kehto_runtime::{RuntimeAdapter, SessionEntry, StatePersistence, create_runtime};
use serde_json::{Value, json};

#[test]
fn web_storage_seed_and_namespace_controls() {
    let web: Value = serde_json::from_str(include_str!("web/storage.json")).unwrap();
    let mut storage = MockStatePersistence::new(MockStatePersistenceOptions {
        seed: serde_json::from_value(web["seed"].clone()).unwrap(),
    });
    let clone = storage.clone();
    assert_eq!(json!(storage.keys("scope:").unwrap()), web["keys"]);
    assert_eq!(
        storage.calculate_bytes("scope:", "scope:one").unwrap(),
        web["bytes"]
    );
    storage.remove("scope:one").unwrap();
    storage.set("scope:three", "third").unwrap();
    assert_eq!(json!(clone.mock.state()), web["added"]);
    storage.clear("scope:").unwrap();
    assert_eq!(json!(clone.mock.state()), web["cleared"]);
    clone.mock.reset();
    assert_eq!(json!(storage.mock.state()), web["reset"]);
    assert!(
        !storage
            .set_with_quota("scope:", "scope:one", "too large", 1)
            .unwrap()
    );
    assert_eq!(storage.get("scope:one").unwrap().as_deref(), Some("first"));
}

#[test]
fn runtime_derives_private_prefixes_before_storage_receives_keys() {
    let env = create_mock_nap_environment(MockOptions::default().with_domains(["storage"]));
    let mut runtime = create_runtime(RuntimeAdapter {
        state_persistence: Box::new(env.state_persistence.clone()),
        ..Default::default()
    });
    let register = |name: &str, publisher: &str| {
        SessionEntry::new(name, "feed", "b".repeat(64))
            .with_domains(["storage"])
            .with_manifest_key(format!("nip5d:35129:{}:feed", publisher.repeat(64)))
    };
    let token = runtime.register_session(register("a", "a"));
    let other = runtime.register_session(register("c", "c"));
    let set = json!({"type":"storage.set","id":"write","key":"draft","value":"hello"});
    let get = json!({"type":"storage.get","id":"read","key":"draft"});
    assert_eq!(
        runtime.handle_bound_message(&token, &set)[0].message["ok"],
        true
    );
    let state = env.state_persistence.mock.state();
    assert_eq!(state.len(), 1);
    assert!(!state.contains_key("draft"));
    assert_eq!(
        runtime.handle_bound_message(&token, &get)[0].message["value"],
        "hello"
    );
    assert_eq!(
        runtime.handle_bound_message(&other, &get)[0].message["value"],
        Value::Null
    );
    env.reset_all();
    assert!(env.state_persistence.mock.state().is_empty());
    assert_eq!(
        runtime.handle_bound_message(&token, &get)[0].message["value"],
        Value::Null
    );
}
