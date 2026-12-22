//! NIP-5A aggregate hashes for a published set of files.
//!
//! The aggregate covers every path declaration and ignores all other tags.
//! This is separate from the single artifact hash of current NIP-5D manifests.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One file declaration from a `path` tag.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PathEntry {
    /// Exact spelling from the signed manifest.
    pub path: String,
    /// Lowercase hex SHA-256 of the file bytes.
    pub sha256: String,
}

/// Hash each sorted `"<hash> <path>\n"` line as UTF-8.
///
/// Sorting follows the JavaScript reference in NIP-5A PR 2287, including the
/// UTF-16 ordering of paths with equal hashes.
///
/// ```
/// use kehto_nip::compute_aggregate_hash;
/// assert_eq!(compute_aggregate_hash(&[]),
///     "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
/// ```
pub fn compute_aggregate_hash(entries: &[PathEntry]) -> String {
    let mut lines: Vec<_> = entries
        .iter()
        .map(|entry| format!("{} {}\n", entry.sha256, entry.path))
        .collect();
    lines.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut hash = Sha256::new();
    for line in lines {
        hash.update(line);
    }
    hex::encode(hash.finalize())
}

/// Extract nonempty path/hash pairs in tag order. No bytes are fetched or checked.
pub fn path_entries_from_tags(tags: &[Vec<String>]) -> Vec<PathEntry> {
    tags.iter()
        .filter_map(|tag| match tag.as_slice() {
            [name, path, sha256, ..]
                if name == "path" && !path.is_empty() && !sha256.is_empty() =>
            {
                Some(PathEntry {
                    path: path.clone(),
                    sha256: sha256.clone(),
                })
            }
            _ => None,
        })
        .collect()
}

/// Return the first nonempty `x` value explicitly marked `aggregate`.
pub fn aggregate_tag_value(tags: &[Vec<String>]) -> Option<&str> {
    tags.iter().find_map(|tag| match tag.as_slice() {
        [name, hash, marker, ..] if name == "x" && marker == "aggregate" && !hash.is_empty() => {
            Some(hash.as_str())
        }
        _ => None,
    })
}

/// Check the declared aggregate against the signed path declarations.
///
/// This checks the aggregate only. Call [`crate::verify_manifest_signature`] to
/// authenticate the event and [`crate::verify_blob_hash`] on each downloaded file.
pub fn verify_aggregate(tags: &[Vec<String>]) -> bool {
    aggregate_tag_value(tags)
        .is_some_and(|value| compute_aggregate_hash(&path_entries_from_tags(tags)) == value)
}
