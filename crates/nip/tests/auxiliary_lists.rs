//! NIP-51 and NIP-65 comparisons against the built web package.

use kehto_nip::{
    ITEM_TAGS, LIST_KINDS, Nip44Decryptor, NostrEvent, PrivateItemsError, SET_KINDS,
    create_nip65_registry, decrypt_private_items, decrypt_private_items_async, get_tag_values,
    is_list_kind, is_set_kind, list_kind_name, parse_list, parse_nip65_relay_list,
    select_read_relays, select_write_relays,
};
use serde_json::{Value, from_value, json};
use std::task::{Context, Poll, Waker};

fn vectors() -> Value {
    serde_json::from_str(include_str!("auxiliary.json")).unwrap()
}

#[test]
fn list_classification_and_fields_match_web() {
    let vectors = &vectors()["nip51"];
    for (name, table) in [("lists", LIST_KINDS), ("sets", SET_KINDS)] {
        assert_eq!(table.len(), vectors[name].as_object().unwrap().len());
        for &(kind, label) in table {
            assert_eq!(vectors[name][kind.to_string()], label);
            assert_eq!(list_kind_name(kind), Some(label));
            assert_eq!(is_list_kind(kind), name == "lists");
            assert_eq!(is_set_kind(kind), name == "sets");
        }
    }
    assert_eq!(json!(ITEM_TAGS), vectors["itemTags"]);
    for vector in vectors["cases"].as_array().unwrap() {
        let event: NostrEvent = from_value(vector["input"].clone()).unwrap();
        let parsed = parse_list(&event);
        assert_eq!(json!(parsed), vector["parsed"]);
        assert_eq!(
            json!(get_tag_values(&parsed.public_items, "p")),
            vector["pubkeys"]
        );
    }
}

fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the fixture signer should return immediately"),
    }
}

#[test]
fn private_reads_skip_empty_content_and_retain_the_original_list() {
    let data = &vectors()["nip51"];
    let decrypt: &Nip44Decryptor<'_, &str> = &|content, pubkey| {
        assert_eq!(content, "CIPHERTEXT");
        assert_eq!(pubkey, "author1");
        Ok(data["plaintext"].as_str().unwrap().to_owned())
    };
    for case in data["cases"].as_array().unwrap() {
        let list = parse_list(&from_value(case["input"].clone()).unwrap());
        let result = decrypt_private_items(&list, decrypt).unwrap();
        if list.encrypted_content.is_some() {
            assert_eq!(json!(result), data["decrypted"]);
        } else {
            assert_eq!(result.private_items, Some(vec![]));
        }
        let signed = ready(decrypt_private_items_async(
            &list,
            async |content, author| decrypt(content, author),
        ));
        assert_eq!(result, signed.unwrap());
        assert_eq!(json!(list), case["parsed"]);
    }
}

#[test]
fn private_item_errors_distinguish_rejected_signing_and_invalid_tags() {
    let data = &vectors()["nip51"];
    let case = data["cases"].as_array().unwrap().last().unwrap();
    let list = parse_list(&from_value(case["input"].clone()).unwrap());
    let declined = decrypt_private_items(&list, |_, _| Err("declined"));
    assert!(matches!(
        declined,
        Err(PrivateItemsError::Decrypt("declined"))
    ));
    for text in [r#"{"not":"an array"}"#, r#"[["ok"],[1,2]]"#, "{"] {
        let bad = decrypt_private_items(&list, |_, _| Ok::<_, &str>(text.to_string()));
        assert!(matches!(bad, Err(PrivateItemsError::InvalidTags(_))));
        assert!(bad.unwrap_err().to_string().contains("string[][]"));
    }
}

#[test]
fn relay_lists_match_web_for_both_directions_and_across_authors() {
    let data = &vectors()["nip65"];
    let mut registry = create_nip65_registry();
    for case in data["cases"].as_array().unwrap() {
        let input: NostrEvent = from_value(case["input"].clone()).unwrap();
        let entries = parse_nip65_relay_list(&input);
        assert_eq!(json!(entries), case["entries"]);
        assert_eq!(registry.ingest(&input), entries);
        assert_eq!(json!(select_read_relays(&entries)), case["read"]);
        assert_eq!(json!(select_write_relays(&entries)), case["write"]);
    }
    let authors: Vec<String> = from_value(data["authors"].clone()).unwrap();
    assert_eq!(json!(registry.resolve_read_relays(&authors)), data["read"]);
    assert_eq!(
        json!(registry.resolve_outbox_relays(&authors)),
        data["write"]
    );
}

#[test]
fn relay_registry_snapshots_and_instances_are_independent() {
    let mut registry = create_nip65_registry();
    let input = from_value(vectors()["nip65"]["cases"][0]["input"].clone()).unwrap();
    let entries = registry.ingest(&input);
    let mut copy = registry.get_relay_list("alice").unwrap();
    copy[0].url = "wss://tampered.example".to_owned();
    assert_eq!(registry.get_relay_list("alice"), Some(entries));
    registry.set_relay_list("alice", &[]);
    assert!(registry.has("alice"));
    assert_eq!(registry.get_relay_list("alice"), Some(vec![]));
    assert!(!create_nip65_registry().has("alice"));
    assert!(registry.delete("alice"));
    assert!(!registry.delete("alice"));
    registry.ingest(&input);
    registry.clear();
    assert!(registry.get_relay_list("alice").is_none());
    assert!(registry.resolve_outbox_relays(&["alice"]).is_empty());
}
