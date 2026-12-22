//! Nostr utilities for Kehto hosts.
//!
//! Start with `verify_artifact` if you already have the signed manifest and
//! bytes. Use `resolve_napplet` to provide a fetcher and an optional cache.
//! A parsed manifest is an untrusted description until verification succeeds.

use serde::{Deserialize, Serialize};

/// NIP-01 wire fields. Deserialization alone never establishes authenticity.
/// All timestamps are Unix seconds and all identifiers are lowercase hex.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NostrEvent {
    /// SHA-256 identifier of the canonical event.
    pub id: String,
    /// Signing public key.
    pub pubkey: String,
    /// Creation time in Unix seconds.
    pub created_at: u64,
    /// Event kind.
    pub kind: u16,
    /// Ordered, signed tags including unknown extensions.
    pub tags: Vec<Vec<String>>,
    /// Signed text content.
    pub content: String,
    /// Schnorr signature of the event ID.
    pub sig: String,
}

fn lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl NostrEvent {
    /// Verify the NIP-01 event ID and Schnorr signature with rust-nostr.
    pub fn verify(&self) -> bool {
        if !lowercase_hex(&self.id, 64)
            || !lowercase_hex(&self.pubkey, 64)
            || !lowercase_hex(&self.sig, 128)
        {
            return false;
        }
        serde_json::to_value(self)
            .and_then(serde_json::from_value::<nostr::event::Event>)
            .is_ok_and(|signed| signed.verify().is_ok())
    }
}

/// Check the NIP-01 event ID and Schnorr signature before fetching the artifact.
///
/// A valid signature alone does not establish a valid manifest or prove
/// that a blob matches it.
pub fn verify_manifest_signature(event: &NostrEvent) -> bool {
    event.verify()
}

/// Compare a blob's SHA-256 with the exact lowercase hex value in a manifest.
pub fn verify_blob_hash(bytes: &[u8], sha256_hex: &str) -> bool {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes)) == sha256_hex
}

pub mod nip5a;
pub use nip5a::*;

mod auxiliary;
pub use auxiliary::*;

pub mod nip5d;
pub use nip5d::*;
