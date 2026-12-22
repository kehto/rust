//! Runtime masks and message policy captured from compiled kehto/web packages.

use kehto_acl::*;
use serde_json::Value;

fn reference() -> Value {
    serde_json::from_str(include_str!("web.json")).unwrap()
}

#[test]
fn public_order_and_storage_bits_match_web() {
    let web = reference();
    let grants = web["grants"].as_array().unwrap();
    assert_eq!(grants.len(), ALL_CAPABILITIES.len());
    let mut granted = CAP_NONE;
    for (name, row) in kehto_acl::capabilities::ALL_CAPABILITIES.iter().zip(grants) {
        assert_eq!(row[0], *name);
        let bit = cap_to_bit(name);
        assert_eq!(row[1], bit, "{name}");
        assert!(bit.is_power_of_two());
        assert_eq!(granted & bit, 0, "duplicate bit for {name}");
        assert_eq!(bits_to_capabilities(bit), [*name]);
        granted |= bit;
    }
    assert_eq!(granted, RUNTIME_CAP_ALL);
    assert_eq!(bits_to_capabilities(u32::MAX), ALL_CAPABILITIES);
}

#[test]
fn retired_or_unmapped_names_never_become_runtime_grants() {
    for name in [
        "sign:event",
        "sign:nip04",
        "sign:nip44",
        "identity:decrypt",
        "",
    ] {
        assert_eq!(cap_to_bit(name), CAP_NONE);
        assert!(!ALL_CAPABILITIES.contains(&name));
    }
    assert_eq!(RUNTIME_CAP_ALL & (1 << 16), 0);
    assert!(bits_to_capabilities(1 << 16).is_empty());
}

#[test]
#[allow(deprecated)] // Protect the persisted legacy layout without exposing signing.
fn historical_masks_refer_to_reassigned_bits_only() {
    assert_eq!(CAP_SIGN_EVENT, cap_to_bit(CAP_IDENTITY_READ));
    assert_eq!(CAP_SIGN_NIP04, cap_to_bit(CAP_KEYS_BIND));
    assert_eq!(CAP_SIGN_NIP44, cap_to_bit(CAP_KEYS_FORWARD));
    assert_eq!(CAP_ALL, 1023);
    assert_eq!(
        resolve_capabilities_nap("signer.signEvent"),
        CapabilityResolution::default()
    );
}

#[test]
fn sender_and_recipient_match_the_web_dispatch_table() {
    let web = reference();
    let cases = web["resolutions"].as_array().unwrap();
    assert!(!cases.is_empty());
    for row in cases {
        let wire_type = row[0].as_str().unwrap();
        let message = NapMessage {
            r#type: wire_type.to_owned(),
        };
        let resolution = resolve_capabilities_nap(&message);
        assert_eq!(
            resolution.sender_cap,
            row[1].as_str(),
            "sender of {wire_type}"
        );
        assert_eq!(
            resolution.recipient_cap,
            row[2].as_str(),
            "recipient of {wire_type}"
        );
        assert_eq!(resolution, resolve_capabilities_nap(wire_type));
        for cap in [resolution.sender_cap, resolution.recipient_cap]
            .into_iter()
            .flatten()
        {
            assert_ne!(
                cap_to_bit(cap),
                CAP_NONE,
                "unknown capability for {wire_type}"
            );
        }
    }
}
