//! Comparison vectors from `@kehto/shell` and malformed NIP-19 records.

use bech32::{Bech32, Hrp};
use kehto_shell::normalize_intent_uri;
use serde_json::Value;

#[test]
fn matches_web_convention_normalization() {
    let rows: Vec<Value> = serde_json::from_str(include_str!("fixtures/web-intents.json")).unwrap();
    for row in rows {
        let uri = row["uri"].as_str().unwrap();
        let actual = normalize_intent_uri(uri, row.get("options"));
        if let Some(expected) = row.get("value") {
            assert_eq!(
                serde_json::to_value(actual.unwrap()).unwrap(),
                *expected,
                "{uri}"
            );
        } else {
            assert_eq!(actual.unwrap_err().to_string(), row["error"], "{uri}");
        }
    }
}

#[test]
fn valid_checksum_does_not_make_an_invalid_recommendation_usable() {
    let invalid = [
        vec![0],
        vec![1, 2, b'x'],
        vec![0, 1, 0xff],
        vec![0, 1, b'x', 0, 1, b'y'],
        vec![1, 0],
        vec![2, 1, b'x'],
        vec![3, 0],
        vec![4, 0],
    ];
    for bytes in invalid {
        let naddr = bech32::encode::<Bech32>(Hrp::parse("naddr").unwrap(), &bytes).unwrap();
        let uri = format!("napplet:note/open#{naddr}");
        assert!(normalize_intent_uri(&uri, None).is_err());
    }
}

#[test]
fn rejects_bogus_naddr_prefix() {
    let wrong = bech32::encode::<Bech32>(Hrp::parse("naddr1x").unwrap(), b"payload").unwrap();
    let uri = format!("napplet:note/open#{wrong}");
    assert!(normalize_intent_uri(&uri, None).is_err());
}

#[test]
fn rejects_malformed_escapes_in_names_before_dispatch() {
    let bad = normalize_intent_uri("napplet:feed/edit?%XX=abc", None).unwrap_err();
    assert_eq!(
        bad.to_string(),
        "Intent URI has malformed percent-encoding in a query name"
    );
}
