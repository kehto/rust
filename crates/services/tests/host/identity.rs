use super::dispatch;
use kehto_runtime::ServiceHandler;
use kehto_services::{
    Badge, IdentityServiceOptions, ProfileData, RelayPermission, ZapReceipt,
    create_identity_service,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn request(operation: &str) -> Value {
    json!({"type":format!("identity.{operation}"),"id":"corr-1","listType":"bookmarks"})
}

#[test]
fn disconnected_account_and_absent_providers_return_web_safe_defaults() {
    let mut service = create_identity_service(IdentityServiceOptions::default());
    assert_eq!(service.descriptor().name, "identity");
    for (operation, field, value) in [
        ("getPublicKey", "pubkey", json!("")),
        ("getRelays", "relays", json!({})),
        ("getProfile", "profile", Value::Null),
        ("getFollows", "pubkeys", json!([])),
        ("getList", "entries", json!([])),
        ("getZaps", "zaps", json!([])),
        ("getMutes", "pubkeys", json!([])),
        ("getBlocked", "pubkeys", json!([])),
        ("getBadges", "badges", json!([])),
    ] {
        assert_eq!(
            dispatch(&mut service, "chat", request(operation)),
            [json!({
                "type":format!("identity.{operation}.result"),"id":"corr-1",(field):value
            })]
        );
    }
    for op in ["sign", "decrypt", "changed", "getPublicKey.result"] {
        assert!(dispatch(&mut service, "chat", request(op)).is_empty());
    }
    service.on_unregistered();
}

#[test]
fn host_data_is_correlated_and_scoped_to_the_current_account() {
    let mut options = IdentityServiceOptions::new(|| Ok("a".repeat(64)));
    options.get_relays = Some(Box::new(|_, _| {
        Ok(BTreeMap::from([(
            "wss://relay.example.com".into(),
            RelayPermission {
                read: true,
                write: true,
            },
        )]))
    }));
    options.get_profile = Some(Box::new(|_, _| {
        Ok(Some(ProfileData {
            name: Some("Alice".into()),
            ..Default::default()
        }))
    }));
    options.get_follows = Some(Box::new(|key, message| {
        assert_eq!(key, "a".repeat(64));
        assert_eq!(message["id"], "corr-1");
        Ok(vec!["f".repeat(64)])
    }));
    options.get_list = Some(Box::new(|list, key, request| {
        assert_eq!(list, "bookmarks");
        assert_eq!(key, "a".repeat(64));
        assert_eq!(request["id"], "corr-1");
        Ok(vec!["note1example".into()])
    }));
    options.get_zaps = Some(Box::new(|_, _| {
        Ok(vec![ZapReceipt {
            event_id: "zap".into(),
            sender: "sender".into(),
            amount: 1,
            content: None,
        }])
    }));
    options.get_mutes = Some(Box::new(|_, _| Ok(vec!["m".repeat(64)])));
    options.get_blocked = Some(Box::new(|_, _| Ok(vec!["b".repeat(64)])));
    options.get_badges = Some(Box::new(|_, _| {
        Ok(vec![Badge {
            id: "badge".into(),
            awarded_by: "issuer".into(),
            name: None,
            description: None,
            image: None,
            thumbs: None,
        }])
    }));
    let mut service = create_identity_service(options);
    for (operation, field, value) in [
        ("getPublicKey", "pubkey", json!("a".repeat(64))),
        (
            "getRelays",
            "relays",
            json!({"wss://relay.example.com":{"read":true,"write":true}}),
        ),
        ("getProfile", "profile", json!({"name":"Alice"})),
        ("getFollows", "pubkeys", json!(["f".repeat(64)])),
        ("getList", "entries", json!(["note1example"])),
        (
            "getZaps",
            "zaps",
            json!([{"eventId":"zap","sender":"sender","amount":1}]),
        ),
        ("getMutes", "pubkeys", json!(["m".repeat(64)])),
        ("getBlocked", "pubkeys", json!(["b".repeat(64)])),
        (
            "getBadges",
            "badges",
            json!([{"id":"badge","awardedBy":"issuer"}]),
        ),
    ] {
        assert_eq!(
            dispatch(&mut service, "chat", request(operation)),
            [json!({
                "type":format!("identity.{operation}.result"),"id":"corr-1",(field):value
            })]
        );
    }
}

#[test]
fn provider_errors_never_leak_details_or_put_an_error_on_get_public_key() {
    let mut options = IdentityServiceOptions::new(|| Err("signer transport details".into()));
    options.get_profile = Some(Box::new(|_, _| Err("private profile store".into())));
    let mut service = create_identity_service(options);
    assert_eq!(
        dispatch(&mut service, "profile", request("getPublicKey")),
        [json!({"type":"identity.getPublicKey.result","id":"corr-1","pubkey":""})]
    );
    assert_eq!(
        dispatch(&mut service, "profile", request("getProfile")),
        [
            json!({"type":"identity.getProfile.result","id":"corr-1","profile":null,
        "error":"identity.getProfile failed"})
        ]
    );
}
