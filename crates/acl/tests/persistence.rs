//! Persisted values, malformed records and policy recovery.

#![cfg(feature = "json")]

use kehto_acl::*;
use serde_json::json;

#[test]
fn serde_matches_wire_case_and_discards_the_ignored_publisher_field() {
    let id: Identity = serde_json::from_value(json!({
        "pubkey": "ignored", "dTag": "chat", "hash": "ff00"
    }))
    .unwrap();
    assert_eq!(to_key(&id), "chat:ff00");
    assert_eq!(
        serde_json::to_value(id).unwrap(),
        json!({"dTag":"chat", "hash":"ff00"})
    );
    let message: NapMessage = serde_json::from_value(json!({
        "type":"relay.publish", "id":"a1", "extra":"discard"
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        json!({"type":"relay.publish"})
    );
    let resolution = resolve_capabilities_nap(message);
    assert_eq!(
        serde_json::to_value(resolution).unwrap(),
        json!({
            "senderCap":"relay:write", "recipientCap":"relay:read"
        })
    );
}

#[test]
fn snapshots_use_compact_web_json_and_preserve_unusual_tag_characters() {
    let chat = Identity::new("chat", "ff00");
    let initial = create_state(DefaultPolicy::Restrictive);
    let state = grant(&initial, &chat, CAP_RELAY_READ);
    let saved = serialize(&state);
    assert_eq!(
        saved,
        r#"{"defaultPolicy":"restrictive","entries":{"chat:ff00":{"caps":1,"blocked":false,"quota":524288}}}"#
    );
    assert_eq!(try_deserialize(&saved).unwrap(), state);
    let tag = Identity::new("雪:☕\n\"notes\"", "ab12");
    let both = block(&state, &tag);
    let reloaded = deserialize(&serialize(&both));
    assert_eq!(reloaded, both);
    assert!(reloaded.entries.contains_key(&to_key(&tag)));
    assert_eq!(try_deserialize(&serialize(&both)).unwrap(), both);
}

#[test]
fn compatibility_loader_recovers_but_strict_loading_rejects_bad_roots() {
    for input in [
        "",
        "not-json",
        "null",
        "[]",
        r#"["restrictive",{}]"#,
        r#"{"defaultPolicy":"unknown","entries":{}}"#,
        r#"{"defaultPolicy":{"restrictive":null},"entries":{}}"#,
        r#"{"defaultPolicy":"restrictive"}"#,
        r#"{"entries":{}}"#,
        r#"{"defaultPolicy":"restrictive","entries":null}"#,
        r#"{"defaultPolicy":"restrictive","entries":42}"#,
        r#"{"defaultPolicy":"restrictive","entries":{"chat:ff00":null}}"#,
    ] {
        assert_eq!(deserialize(input), AclState::default(), "{input}");
        assert!(try_deserialize(input).is_err(), "{input}");
    }
}

#[test]
fn malformed_records_never_become_grants_in_an_explicit_policy() {
    let input = r#"{
        "defaultPolicy":"restrictive",
        "entries":{
            "chat:ff00":{"caps":1,"blocked":false,"quota":524288,"extra":1},
            "bad:mask":{"caps":"1","blocked":true,"quota":10},
            "bad:flag":{"caps":1,"blocked":0,"quota":10},
            "bad:quota":{"caps":1,"blocked":false},
            "bad:shape":[1,false,10]
        }
    }"#;
    let valid = grant(
        &create_state(DefaultPolicy::Restrictive),
        &Identity::new("chat", "ff00"),
        CAP_RELAY_READ,
    );
    assert_eq!(deserialize(input), valid);
    assert!(try_deserialize(input).is_err());
    let unsafe_quota = r#"{"defaultPolicy":"restrictive","entries":{"chat:ff00":{"caps":1,"blocked":false,"quota":-1}}}"#;
    assert!(try_deserialize(unsafe_quota).is_err());
    assert_eq!(
        deserialize(unsafe_quota),
        create_state(DefaultPolicy::Restrictive)
    );
}

#[test]
fn loose_array_keys_are_web_compatible_but_cannot_be_used_as_principals() {
    let raw = r#"{"defaultPolicy":"restrictive","entries":[{"caps":1,"blocked":false,"quota":0}]}"#;
    let loaded = deserialize(raw);
    assert_eq!(loaded.entries["0"].caps, CAP_RELAY_READ);
    assert!(!check(&loaded, &Identity::new("0", ""), CAP_RELAY_READ));
    assert!(try_deserialize(raw).is_err());
}

#[test]
fn host_reports_only_web_recovery_and_never_reveals_snapshot_contents() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!("web.json")).unwrap();
    let mut warnings = Vec::new();
    for row in vectors["imports"].as_array().unwrap() {
        let input = row[0].as_str().unwrap();
        let before = warnings.len();
        let imported = deserialize_with_report(input, |warning| warnings.push(warning));
        assert_eq!(serde_json::to_value(&imported).unwrap(), row[1], "{input}");
        assert_eq!(imported, deserialize(input));
        match try_deserialize(input) {
            Ok(strict) => {
                assert_eq!(strict, imported);
                assert_eq!(warnings.len(), before, "{input}");
            }
            Err(_) => assert_eq!(warnings.len(), before + 1, "{input}"),
        }
    }
    assert_eq!(warnings.len(), 7);
    let warning = warnings[0];
    assert!(warning.starts_with(KEHTO_ACL_WEB_RECOVERY));
    assert!(warning.contains("may widen access"));
    assert!(warning.contains("try_deserialize"));
    assert!(warning.contains("once per affected import"));
    for forbidden in ["private", "secret", "second", "chat", "ff00", "524288"] {
        assert!(!warning.contains(forbidden));
    }
    assert!(warnings.into_iter().all(|message| message == warning));
}
