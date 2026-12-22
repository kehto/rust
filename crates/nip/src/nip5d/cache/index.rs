use indexmap::IndexMap;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub(super) fn component(value: &str) -> String {
    utf8_percent_encode(value, COMPONENT).to_string()
}

pub(super) fn aggregate_key(d_tag: &str, hash: &str) -> String {
    format!("{}:{hash}", component(d_tag))
}

/// Build a cache key for a replaceable or addressable coordinate. This is
/// independent of an immutable artifact hash and the intent catalog ID.
///
/// ```
/// use kehto_nip::coordinate_key;
/// assert_eq!(coordinate_key(35129, "pub", "a:b/c"), "35129:pub:a%3Ab%2Fc");
/// ```
pub fn coordinate_key(kind: u16, pubkey: &str, d_tag: &str) -> String {
    format!("{kind}:{pubkey}:{}", component(d_tag))
}

/// Cache pointer to a previously resolved artifact. It is only a freshness
/// hint. A signed manifest and verified bytes are still required for playback.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedCoordinate {
    /// Stable cache coordinate.
    pub key: String,
    /// Manifest kind.
    pub kind: u16,
    /// Manifest author.
    pub pubkey: String,
    /// Literal identifier.
    pub d_tag: String,
    /// Last successfully resolved content identity.
    pub aggregate_hash: String,
    /// Last successful resolution in Unix milliseconds.
    pub last_resolved_at: u64,
    /// Foreground refresh interval, in milliseconds.
    pub foreground_ttl_ms: u64,
    /// Background refresh interval, in milliseconds.
    pub background_ttl_ms: u64,
}

impl CachedCoordinate {
    /// Use the web defaults of 15 minutes in the foreground and one hour in
    /// the background. Set either TTL to `u64::MAX` for no expiry.
    pub fn new(kind: u16, pubkey: &str, d_tag: &str, aggregate_hash: &str, now: u64) -> Self {
        Self {
            key: coordinate_key(kind, pubkey, d_tag),
            kind,
            pubkey: pubkey.into(),
            d_tag: d_tag.into(),
            aggregate_hash: aggregate_hash.into(),
            last_resolved_at: now,
            foreground_ttl_ms: 15 * 60 * 1000,
            background_ttl_ms: 60 * 60 * 1000,
        }
    }
}

/// Check the relevant refresh interval. A coordinate exactly at its TTL
/// boundary is still fresh, matching the web resolver.
pub fn is_coordinate_fresh(coordinate: &CachedCoordinate, now: u64, background: bool) -> bool {
    let ttl = if background {
        coordinate.background_ttl_ms
    } else {
        coordinate.foreground_ttl_ms
    };
    now.saturating_sub(coordinate.last_resolved_at) <= ttl
}

/// Storage accounting for one immutable blob.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletBlobIndexEntry {
    /// Byte length.
    pub size: u64,
    /// Last access in Unix milliseconds.
    pub last_accessed: u64,
    /// Number of references from retained aggregate records.
    pub ref_count: usize,
}

/// Storage accounting for one fully verified resolution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletAggregateIndexEntry {
    /// Manifest identifier.
    pub d_tag: String,
    /// Verified aggregate or current artifact hash.
    pub aggregate_hash: String,
    /// Cache key used for the stored record.
    pub key: String,
    /// File digests in declaration order.
    pub blob_hashes: Vec<String>,
    /// Byte length of the serialized record.
    pub size: u64,
    /// Last access in Unix milliseconds.
    pub last_accessed: u64,
    /// Coordinate associated with the most recent write.
    pub coordinate_key: String,
}

/// Serializable storage index. This has the same JSON field names as the web
/// cache. Untrusted index metadata never supplies executable artifact bytes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletArtifactCacheIndex {
    /// Index schema version.
    pub schema_version: u32,
    /// Last update in Unix milliseconds.
    pub updated_at: u64,
    /// Blobs keyed by their hash.
    pub blobs: IndexMap<String, NappletBlobIndexEntry>,
    /// Aggregates keyed by escaped d-tag and content identity.
    pub aggregates: IndexMap<String, NappletAggregateIndexEntry>,
    /// Coordinate freshness records keyed by [`coordinate_key`].
    pub coordinates: IndexMap<String, CachedCoordinate>,
}

impl NappletArtifactCacheIndex {
    pub(super) const VERSION: u32 = 1;

    pub(super) fn empty(now: u64) -> Self {
        Self {
            schema_version: Self::VERSION,
            updated_at: now,
            blobs: IndexMap::new(),
            aggregates: IndexMap::new(),
            coordinates: IndexMap::new(),
        }
    }

    /// Approximate retained bytes, excluding the index itself.
    pub fn cached_size(&self) -> u64 {
        self.blobs
            .values()
            .map(|b| b.size)
            .chain(self.aggregates.values().map(|a| a.size))
            .fold(0, u64::saturating_add)
    }

    pub(super) fn rewrite_ref_counts(&mut self) {
        for entry in self.blobs.values_mut() {
            entry.ref_count = 0;
        }
        for hash in self
            .aggregates
            .values()
            .flat_map(|entry| &entry.blob_hashes)
        {
            if let Some(blob) = self.blobs.get_mut(hash) {
                blob.ref_count += 1;
            }
        }
    }

    pub(super) fn eviction_order(&self, active: &BTreeSet<String>) -> Vec<String> {
        let current: BTreeSet<_> = self
            .coordinates
            .values()
            .map(|c| &c.aggregate_hash)
            .collect();
        let mut keys: Vec<_> = self.aggregates.keys().cloned().collect();
        keys.sort_by_key(|key| {
            let item = &self.aggregates[key];
            let pinned = active.contains(key);
            (
                pinned,
                !pinned && current.contains(&item.aggregate_hash),
                item.last_accessed,
            )
        });
        keys
    }
}
