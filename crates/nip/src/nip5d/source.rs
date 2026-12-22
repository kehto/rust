use super::{media::mime_type, unique_tag};
use crate::lowercase_hex;
use nostr::{
    key::PublicKey,
    nips::{
        nip05::Nip05Address,
        nip19::{FromBech32, Nip19Coordinate},
    },
};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use url::Url;

/// Independent source archive declaration. Check the digest with
/// [`crate::verify_blob_hash`] before unpacking.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceArchive {
    /// Absolute HTTPS URL without credentials or fragment.
    pub url: String,
    /// SHA-256 of the downloaded archive before decompression.
    pub sha256: String,
    /// MIME type of the archive.
    pub mime_type: String,
}

/// Informational source metadata accepted from manifest tags.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceMetadata {
    /// Repository or archive location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Lowercase full Git commit ID, present only alongside a usable source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    /// Independently downloadable, digest-pinned source archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_archive: Option<SourceArchive>,
}

fn segment(value: &str) -> Option<String> {
    // NIP-34 uses RFC 3986 percent-encoding, without form semantics.
    if value.is_empty()
        || value.split('%').skip(1).any(|part| {
            part.as_bytes()
                .get(..2)
                .is_none_or(|bytes| !bytes.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return None;
    }
    percent_decode_str(value)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

fn relay_hint(value: &str) -> bool {
    let Some(hint) = segment(value) else {
        return false;
    };
    let address = if hint.contains("://") {
        hint
    } else {
        format!("wss://{hint}")
    };
    Url::parse(&address).is_ok_and(|url| url.has_host() && matches!(url.scheme(), "ws" | "wss"))
}

fn repository_location(value: &str) -> bool {
    if value.contains(['#', '?']) {
        return false;
    }
    let mut path = value.split('/');
    let authority = path.next().unwrap_or_default();
    let parts: Vec<_> = path.collect();
    if parts.is_empty() {
        // NIP-5D §Source requires a kind-30617 coordinate. Web 0.8.1 accepts
        // arbitrary nostr:// strings, including naddrs of other kinds.
        return Nip19Coordinate::from_bech32(authority).is_ok_and(|addr| {
            addr.coordinate.kind.as_u16() == 30617 && !addr.coordinate.identifier.is_empty()
        });
    }
    let publisher = if authority.starts_with("npub1") {
        PublicKey::from_bech32(authority).is_ok()
    } else {
        Nip05Address::parse(authority).is_ok()
    };
    publisher
        && match parts.as_slice() {
            [id] => segment(id).is_some(),
            [hint, id] => relay_hint(hint) && segment(id).is_some(),
            _ => false,
        }
}

fn invalid_location_text(value: &str) -> bool {
    value.is_empty()
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

/// Recognize repository or archive URL syntax, including NIP-34 clone URLs
/// and Git's scp-style SSH locations. This helper performs no network lookup.
pub fn is_source_location(value: &str) -> bool {
    if invalid_location_text(value) {
        return false;
    }
    if let Some(path) = value.strip_prefix("nostr://") {
        return repository_location(path);
    }
    if value.contains("://") {
        return Url::parse(value).is_ok_and(|url| {
            url.has_host() && matches!(url.scheme(), "http" | "https" | "ssh" | "git")
        });
    }
    let Some((user_host, path)) = value.split_once(':') else {
        return false;
    };
    // Scheme-only strings are ambiguous with a bare SSH hostname. Keep
    // reserved URLs out of this fallback, even when their slashes are missing.
    if user_host.contains(['/', '?', '#'])
        || path.is_empty()
        || matches!(
            user_host.to_ascii_lowercase().as_str(),
            "http" | "https" | "file" | "nostr" | "javascript" | "data" | "vbscript"
        )
        || (user_host.len() == 1 && path.starts_with('/'))
    {
        return false;
    }
    let host = match user_host.split_once('@') {
        Some(("", _)) => return false,
        Some((_, host)) => host,
        None => user_host,
    };
    !host.is_empty() && !host.contains('@')
}

fn parse_archive(tags: &[Vec<String>]) -> Option<SourceArchive> {
    let [_, location, hash, mime] = unique_tag(tags, "source-archive")? else {
        return None;
    };
    let url = Url::parse(location).ok()?;
    // URL parsers can repair an absent authority, strip tabs and drop empty
    // userinfo. The signed value must itself be an absolute HTTPS URL.
    let (scheme, rest) = location.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if invalid_location_text(location)
        || !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains('@')
        || url.fragment().is_some()
        || !lowercase_hex(hash, 64)
        || !mime_type(mime)
    {
        return None;
    }
    Some(SourceArchive {
        url: location.clone(),
        sha256: hash.clone(),
        mime_type: mime.clone(),
    })
}

/// Extract usable source fields without making playback depend on metadata.
///
/// HTTP(S) cannot distinguish an archive from a repository by URL alone.
/// Like Kehto web, keep a valid commit pin alongside any usable source.
pub fn parse_source_metadata(tags: &[Vec<String>]) -> SourceMetadata {
    let source = match unique_tag(tags, "source") {
        Some([_, location]) if is_source_location(location) => Some(location.clone()),
        _ => None,
    };
    let source_commit = match unique_tag(tags, "source-commit") {
        Some([_, id]) if source.is_some() && (lowercase_hex(id, 40) || lowercase_hex(id, 64)) => {
            Some(id.clone())
        }
        _ => None,
    };
    SourceMetadata {
        source,
        source_commit,
        source_archive: parse_archive(tags),
    }
}
