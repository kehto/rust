//! Manifest discovery, verification, retrieval and caching for NIP-5D.
//!
//! Use [`parse_napplet_manifest`] for an untrusted catalog preview.
//! Only a [`VerifiedArtifact`] carries the verified bytes and identity to a shell.

mod cache;
mod decoding;
mod legacy;
mod manifest;
mod media;
mod resolver;
mod source;

pub use crate::{verify_blob_hash, verify_manifest_signature};
pub use cache::*;
pub use decoding::PublicationText;
pub use manifest::*;
pub use media::*;
pub use resolver::*;
pub use source::*;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Stable error categories shared with the web resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NappletResolutionErrorCode {
    /// Event ID or signature failed verification.
    InvalidSignature,
    /// The signed event does not describe a supported napplet.
    InvalidManifest,
    /// A legacy manifest's digest does not cover its path declarations.
    AggregateMismatch,
    /// An artifact differed from the signed hash.
    BlobHashMismatch,
    /// No server returned matching bytes.
    BlobUnavailable,
    /// No verified file represents the applet's entry document.
    MissingIndex,
}

/// A failed resolution. Match [`Self::code`] instead of parsing the error text.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct NappletResolutionError {
    /// Machine-readable guard that rejected the input.
    pub code: NappletResolutionErrorCode,
    /// Text suitable for a host diagnostic.
    pub message: String,
}

impl NappletResolutionError {
    /// Create an error for a host-supplied fetcher.
    pub fn new(code: NappletResolutionErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(NappletResolutionErrorCode::InvalidManifest, message)
    }
}

/// A verified result or a specific failed guard.
pub type ResolutionResult<T> = Result<T, NappletResolutionError>;

fn tags_named<'a>(tags: &'a [Vec<String>], name: &'a str) -> impl Iterator<Item = &'a [String]> {
    tags.iter()
        .filter(move |tag| tag.first().is_some_and(|s| s == name))
        .map(Vec::as_slice)
}

fn unique_tag<'a>(tags: &'a [Vec<String>], name: &'a str) -> Option<&'a [String]> {
    let mut matching = tags_named(tags, name);
    let tag = matching.next()?;
    matching.next().is_none().then_some(tag)
}
