//! NAP-WEBRTC, napplet/naps#59 at fb4dd6f0, byte payloads.

use base64::{Engine, engine::general_purpose::STANDARD};

/// Encode one binary WebRTC payload for the JSON wire.
///
/// ```
/// use kehto_services::encode_webrtc_bytes;
/// assert_eq!(encode_webrtc_bytes(&[0, 1, 2, 255]), "AAEC/w==");
/// ```
pub fn encode_webrtc_bytes(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Decode canonical padded RFC 4648 base64. Invalid padding, nonzero pad
/// bits, whitespace and URL-safe characters all produce `None`.
///
/// ```
/// use kehto_services::decode_webrtc_bytes;
/// assert_eq!(decode_webrtc_bytes("AAEC/w=="), Some(vec![0, 1, 2, 255]));
/// assert_eq!(decode_webrtc_bytes("AAEC/x=="), None);
/// ```
pub fn decode_webrtc_bytes(value: &str) -> Option<Vec<u8>> {
    STANDARD.decode(value).ok()
}
