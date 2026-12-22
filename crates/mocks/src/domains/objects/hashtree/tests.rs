//! Simulate host state changes that a guest cannot trigger.
use crate::{create_mock_hashtree_service, linux_distros, mock_pubkey};
use serde_json::{Value, json};

#[test]
fn stop_returning_bytes_after_corruption_or_sign_out() {
    let service = create_mock_hashtree_service(Default::default());
    let hash = linux_distros()[0]["sha256"].as_str().unwrap();
    let publish = |name: &str, visibility: &str| {
        let result = service.dispatch(
            "one",
            &json!({"id":"p","type":"hashtree.publishRoot","request":{
                "treeName":name,"visibility":visibility,"cid":{"hash":hash}
            }}),
        );
        result[0]["result"]["ref"].as_str().unwrap().to_owned()
    };
    let read = |reference: &str, length: usize| -> Value {
        service.dispatch(
            "one",
            &json!({"id":"r","type":"hashtree.read","ref":reference,
            "options":{"length":length}}),
        )[0]["result"]
            .clone()
    };
    let private = publish("notes", "private");
    let shared = publish("shared", "link-visible");
    let without_secret = shared.split_once('#').unwrap().0;
    let root = format!("htree://{}/distros", mock_pubkey("alice"));
    assert!(private.ends_with("#private"));
    assert_eq!(read(&private, 1)["blob"], read(hash, 1)["blob"]);
    assert_eq!(read(&shared, 1)["ok"], true);
    assert_eq!(read(without_secret, 1)["error"], "missing-key");
    assert_eq!(read(&root, 1)["error"], "is-directory");
    assert_eq!(read(hash, 1 << 21)["error"], "too-large");
    service
        .mock
        .lock()
        .options
        .overrides
        .insert("hashtree".into(), json!({"signedIn":false}));
    assert_eq!(
        read(&private, 1),
        json!({"ok":false,"error":"not-signed-in"})
    );
    assert_eq!(read(&shared, 1)["ok"], true);
    for broken in ["SGkK", "%bad"] {
        service.mock.lock().data["nodes"][hash]["bytes"] = broken.into();
        assert_eq!(read(hash, 1), json!({"ok":false,"error":"fetch-failed"}));
        assert_eq!(read(&shared, 1), json!({"ok":false,"error":"fetch-failed"}));
    }
}
