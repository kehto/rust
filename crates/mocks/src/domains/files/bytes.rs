//! Byte utilities shared by virtual files, media and object stores.

use crate::{hash_label, mock_hex};
use base64::{Engine as _, engine::general_purpose::STANDARD};

/// Encode bytes using the padded standard base64 alphabet required by NAP-FS and NAP-RESOURCE.
///
/// ```
/// assert_eq!(kehto_mocks::encode_base64(&[0, 1, 2, 255]), "AAEC/w==");
/// ```
pub fn encode_base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Reproduce the web test double's byte stream for a fixture label.
pub fn placeholder_bytes(label: &str, length: usize) -> Vec<u8> {
    hex::decode(mock_hex(label, length * 2)).expect("mock_hex emits two hex digits per byte")
}

/// Generate a synthetic test identifier that matches the web fixture's `sha256` field.
///
/// This deterministic label carries no integrity guarantee. Never use it to verify a download.
pub fn placeholder_sha256(bytes: &[u8]) -> String {
    let latin1: String = bytes.iter().copied().map(char::from).collect();
    let hash = hash_label(&latin1);
    mock_hex(&format!("sha256:bytes:{hash}:{}", bytes.len()), 64)
}

const BINARY: &str = "application/octet-stream";
const EXTENSIONS: &[(&str, &str)] = &[
    (".iso", "application/x-iso9660-image"),
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".svg", "image/svg+xml"),
    (".pdf", "application/pdf"),
    (".json", "application/json"),
    (".txt", "text/plain"),
    (".md", "text/markdown"),
];

/// Infer a fixture's media type from its extension.
pub fn mime_for_file_name(name: &str) -> &'static str {
    let extension = name.rfind('.').map_or("", |i| &name[i..]);
    EXTENSIONS
        .iter()
        .find(|(ext, _)| ext.eq_ignore_ascii_case(extension))
        .map_or(BINARY, |(_, mime)| *mime)
}

/// Return the synthetic download extension including the leading dot.
pub fn extension_for_mime(mime: &str) -> &'static str {
    EXTENSIONS
        .iter()
        .find(|(_, value)| *value == mime)
        .map_or(".bin", |(ext, _)| *ext)
}

/// Recognize fixture image and PDF signatures, defaulting to opaque bytes.
pub fn sniff_mime(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'%', b'P', b'D', b'F', ..] => "application/pdf",
        _ => {
            let text = String::from_utf8_lossy(bytes);
            let start = text.trim_start_matches(['\u{feff}', ' ', '\n', '\r', '\t']);
            if start.starts_with("<?xml") || start.to_ascii_lowercase().contains("<svg") {
                "image/svg+xml"
            } else {
                BINARY
            }
        }
    }
}
