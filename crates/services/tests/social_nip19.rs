//! NAP-COMMON PR #67 at 8cd0eae. Known answers captured from
//! createCommonService().handleMessage("common.encodeNip19") in kehto/web
//! cce65053. The byte order of the TLVs matters for string-level parity.
use bech32::{Bech32, Hrp};
use kehto_services::{CommonNip19EncodeInput, decode_nip19, encode_nip19};
use serde_json::json;

#[test]
fn matches_web_public_identifiers() {
    let vectors = [
        (
            json!({"type":"npub","hex":"0000000000000000000000000000000000000000000000000000000000000000"}),
            "npub1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqzqujme",
        ),
        (
            json!({"type":"note","hex":"abababababababababababababababababababababababababababababababab"}),
            "note14w46h2at4w46h2at4w46h2at4w46h2at4w46h2at4w46h2at4w4sfreljc",
        ),
        (
            json!({"type":"nprofile","pubkey":"0000000000000000000000000000000000000000000000000000000000000000","relays":["wss://relay.example","wss://relay.two"]}),
            "nprofile1qyfhwumn8ghj7un9d3shjtn90psk6urvv5qs7amnwvaz7tmjv4kxz7fww3mk7qpqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq35xla7",
        ),
        (
            json!({"type":"nevent","eventId":"abababababababababababababababababababababababababababababababab","relays":["wss://relay.example","wss://relay.two"],"author":"0000000000000000000000000000000000000000000000000000000000000000","kind":1}),
            "nevent1qvzqqqqqqypzqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqyfhwumn8ghj7un9d3shjtn90psk6urvv5qs7amnwvaz7tmjv4kxz7fww3mk7qpq4w46h2at4w46h2at4w46h2at4w46h2at4w46h2at4w46h2at4w4ssls7z2",
        ),
        (
            json!({"type":"naddr","pubkey":"0000000000000000000000000000000000000000000000000000000000000000","relays":["wss://relay.example","wss://relay.two"],"identifier":"日本","kind":35129}),
            "naddr1qvzqqqyf8ypzqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqyfhwumn8ghj7un9d3shjtn90psk6urvv5qs7amnwvaz7tmjv4kxz7fww3mk7qqxu6t6te5u4s0h2lx0",
        ),
        (
            json!({"type":"nrelay","relay":"wss://relay.example"}),
            "nrelay1waehxw309aex2mrp0yhx27rpd4cxceg5v3wzn",
        ),
        (
            json!({"type":"nevent","eventId":"abababababababababababababababababababababababababababababababab","relays":[]}),
            "nevent1qqs2h2at4w46h2at4w46h2at4w46h2at4w46h2at4w46h2at4w46h2cdayrhd",
        ),
    ];
    for (fields, encoded) in vectors {
        let input: CommonNip19EncodeInput = serde_json::from_value(fields.clone()).unwrap();
        assert_eq!(encode_nip19(&input).as_deref(), Ok(encoded));
        let decoded = decode_nip19(encoded).unwrap();
        assert_eq!(decoded, input);
        assert_eq!(json!(decoded), fields);
    }
}

fn bech32(prefix: &str, data: &[u8]) -> String {
    bech32::encode::<Bech32>(Hrp::parse(prefix).unwrap(), data).unwrap()
}

#[test]
fn preserves_unknown_tlvs_only_as_ignored_input() {
    let mut tlv = vec![13, 1, 200, 0, 32];
    tlv.extend([0; 32]);
    let input = decode_nip19(&bech32("nprofile", &tlv)).unwrap();
    assert_eq!(
        json!(input),
        json!({"type":"nprofile","pubkey":"00".repeat(32),"relays":[]})
    );
}

#[test]
fn rejects_private_keys_and_malformed_lengths_without_echoing_input() {
    let private = bech32("nsec", &[12; 32]);
    assert_eq!(decode_nip19(&private), Err("unsupported NIP-19 type"));
    for invalid in [
        "not bech32".into(),
        "x".repeat(5001),
        bech32("npub", &[9; 31]),
        bech32("nprofile", &[0]),
        bech32("nevent", &[0, 2, 1]),
        bech32("naddr", &[0, 0]),
        bech32("nrelay", &[255]),
        bech32("nrelay", b"wss://relay.example") + "q",
    ] {
        assert_eq!(decode_nip19(&invalid), Err("invalid-nip19"));
    }
    for input in [
        CommonNip19EncodeInput::Npub {
            hex: "f".repeat(63),
        },
        CommonNip19EncodeInput::Nprofile {
            pubkey: "f".repeat(64),
            relays: vec!["x".repeat(256)],
        },
        CommonNip19EncodeInput::Nprofile {
            pubkey: "f".repeat(64),
            relays: vec!["x".repeat(250); 21],
        },
    ] {
        assert_eq!(encode_nip19(&input), Err("invalid-nip19"));
    }
}

#[test]
fn permits_nip19_values_longer_than_a_bitcoin_address() {
    let p = CommonNip19EncodeInput::Nprofile {
        pubkey: "ab".repeat(32),
        relays: vec![format!("wss://{}.example", "a".repeat(40)); 15],
    };
    let link = encode_nip19(&p).unwrap();
    assert!(link.len() > 1023);
    assert_eq!(decode_nip19(&link), Ok(p));
}
