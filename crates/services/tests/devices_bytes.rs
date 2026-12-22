//! Shared vectors from kehto/web cce65053, webrtc-bytes.test.ts.

use kehto_services::{decode_webrtc_bytes, encode_webrtc_bytes};

#[test]
fn padded_standard_encoding_matches_the_web_projection() {
    for (text, bytes) in [
        ("", &[][..]),
        ("AAEC/w==", &[0, 1, 2, 255]),
        ("/w==", &[255]),
        ("//8=", &[255, 255]),
        ("////", &[255, 255, 255]),
    ] {
        assert_eq!(decode_webrtc_bytes(text).as_deref(), Some(bytes));
        assert_eq!(encode_webrtc_bytes(bytes), text);
    }
    let bytes = (0..100_000).map(|i| (i * 31) as u8).collect::<Vec<_>>();
    assert_eq!(
        decode_webrtc_bytes(&encode_webrtc_bytes(&bytes)),
        Some(bytes)
    );
}

#[test]
fn rejects_every_noncanonical_web_vector() {
    for text in [
        "AAEC/x==",
        "AAEC/w",
        "AAEC /w==",
        "AAEC/w==\n",
        "AAEC_w==",
        "-w==",
        "data:application/octet-stream;base64,AAEC/w==",
        "AA==AA==",
    ] {
        assert_eq!(decode_webrtc_bytes(text), None, "{text}");
    }
}
