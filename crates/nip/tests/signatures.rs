//! NIP-01 verification against events signed by nostr-tools 2.23.3.

use kehto_nip::{NostrEvent, verify_blob_hash, verify_manifest_signature};

#[test]
fn signed_event_and_blob_are_verified_independently() {
    let event: NostrEvent = serde_json::from_str(include_str!("fixtures/named.json")).unwrap();
    assert!(verify_manifest_signature(&event));
    let bytes = include_bytes!("fixtures/named.html");
    let hash = &event.tags[1][1];
    assert!(verify_blob_hash(bytes, hash));
    assert!(!verify_blob_hash(bytes, &hash.to_uppercase()));
    assert!(!verify_blob_hash(&bytes[..bytes.len() - 1], hash));

    let mut tampered = event.clone();
    tampered.content.push('!');
    assert!(!verify_manifest_signature(&tampered));
    tampered = event.clone();
    tampered.tags.push(vec!["R".into(), "keys".into()]);
    assert!(!verify_manifest_signature(&tampered));
    tampered = event.clone();
    tampered.id = "ab".repeat(32);
    assert!(!verify_manifest_signature(&tampered));
    tampered.id.clear();
    assert!(!verify_manifest_signature(&tampered));
    tampered = event.clone();
    tampered.pubkey.make_ascii_uppercase();
    assert!(!verify_manifest_signature(&tampered));
    tampered = event.clone();
    tampered.sig = "00".repeat(64);
    assert!(!verify_manifest_signature(&tampered));
    tampered.sig.pop();
    assert!(!verify_manifest_signature(&tampered));
    tampered = event;
    tampered.tags.push(Vec::new());
    assert!(!verify_manifest_signature(&tampered));
}
