//! Optional cache with a host-supplied key/value backend. The resolver always
//! verifies the signed event and rehashes cached bytes before returning them.

mod index;
mod storage;

pub use index::*;
pub use storage::*;

use super::VerifiedArtifact;
use NappletCacheDiagnostic as Diagnostic;
use index::{aggregate_key, component};
use serde_json::json;
use std::{collections::BTreeSet, io};

/// Complete host cache contract. Use this trait to replace storage policy,
/// or implement only [`CacheStorage`] to keep Kehto's coordinate, pin and
/// eviction behavior. Unavailable blobs are cache misses. Read and write
/// failures during resolution should never prevent a verified network load.
pub trait NappletArtifactCache: Send {
    /// Recover untrusted bytes. The resolver always hashes them before use.
    fn read_blob(&mut self, sha256_hex: &str) -> Option<Vec<u8>>;
    /// Discard a failed cache entry.
    fn delete_blob(&mut self, sha256_hex: &str);
    /// Persist only a complete verified resolution.
    fn write_verified_resolution(&mut self, artifact: &VerifiedArtifact);
    /// Store the latest content identity for a coordinate.
    fn write_coordinate(&mut self, coordinate: CachedCoordinate) -> io::Result<()>;
    /// Look up a coordinate and check its foreground or background TTL.
    /// Timestamps are Unix milliseconds. `None` uses the cache clock.
    fn get_coordinate(
        &self,
        kind: u16,
        pubkey: &str,
        d_tag: &str,
        now: Option<u64>,
        background: bool,
    ) -> Option<(&CachedCoordinate, bool)>;
    /// Refresh the access timestamps of a record and its blobs.
    fn touch_aggregate(&mut self, d_tag: &str, hash: &str, now: Option<u64>) -> io::Result<()>;
    /// Keep a running applet's files through ordinary eviction.
    fn mark_aggregate_active(&mut self, d_tag: &str, hash: &str);
    /// Return a running applet's files to ordinary eviction.
    fn release_aggregate_active(&mut self, d_tag: &str, hash: &str);
    /// Reclaim storage under the cache's budget policy.
    fn prune(&mut self, now: Option<u64>);
}

/// A cache with per-coordinate freshness, shared blob storage, active pins
/// and quota-based eviction. A native host can choose its own [`CacheStorage`].
pub struct CacheStorageNappletArtifactCache {
    options: OpenNappletArtifactCacheOptions,
    storage: Box<dyn CacheStorage>,
    index: NappletArtifactCacheIndex,
    active: BTreeSet<String>,
}

/// Open an optional cache. If unavailable, pass the resulting `None` through
/// to the resolver to keep network-only loading.
///
/// ```
/// use kehto_nip::{MemoryCacheStorage, OpenNappletArtifactCacheOptions, open_napplet_artifact_cache};
/// let options = OpenNappletArtifactCacheOptions::new(MemoryCacheStorage::default());
/// let cache = open_napplet_artifact_cache(options).unwrap();
/// assert!(cache.snapshot_index().aggregates.is_empty());
/// ```
pub fn open_napplet_artifact_cache(
    mut options: OpenNappletArtifactCacheOptions,
) -> Option<CacheStorageNappletArtifactCache> {
    let mut storage = options.cache_storage.take()?;
    if options.require_storage_estimate
        && !matches!(storage.estimate(),Ok(Some(estimate)) if estimate.quota > 0)
    {
        options.diagnostic(Diagnostic::StorageEstimateUnavailable);
        return None;
    }
    let bytes = match storage.read(&index_key(&options.cache_name)) {
        Ok(bytes) => bytes,
        Err(_) => {
            options.diagnostic(Diagnostic::CacheOpenFailed);
            return None;
        }
    };
    let index = bytes
        .and_then(|bytes| serde_json::from_slice::<NappletArtifactCacheIndex>(&bytes).ok())
        .filter(|index| index.schema_version == NappletArtifactCacheIndex::VERSION)
        .unwrap_or_else(|| NappletArtifactCacheIndex::empty((options.now)()));
    Some(CacheStorageNappletArtifactCache {
        options,
        storage,
        index,
        active: BTreeSet::new(),
    })
}

fn index_key(namespace: &str) -> String {
    format!("{namespace}/index.json")
}

fn aggregate_record(artifact: &VerifiedArtifact, hashes: &[String], now: u64) -> Vec<u8> {
    // Match the web cache's v1 subset. The resolver never reads this copy of
    // index.html for execution. Only raw blobs go through digest verification.
    let m = artifact.manifest();
    let mut manifest = json!({
        "kind": m.kind, "pubkey": m.pubkey, "dTag": m.d_tag,
        "paths": m.paths, "requires": m.requires,
    });
    if let Some(title) = &m.title {
        manifest["title"] = json!(title);
    }
    if let Some(description) = &m.description {
        manifest["description"] = json!(description);
    }
    json!({
        "schemaVersion": NappletArtifactCacheIndex::VERSION,
        "dTag": m.d_tag, "aggregateHash": m.aggregate_hash, "manifest": manifest,
        "indexHtml": artifact.index_html(), "blobHashes": hashes, "writtenAt": now,
    })
    .to_string()
    .into_bytes()
}

impl CacheStorageNappletArtifactCache {
    /// Inspect the index without exposing mutable storage records.
    pub fn snapshot_index(&self) -> &NappletArtifactCacheIndex {
        &self.index
    }

    /// Store a freshness hint. A hint does not authorize loading the artifact.
    pub fn write_coordinate(&mut self, mut coordinate: CachedCoordinate) -> io::Result<()> {
        coordinate.key = coordinate_key(coordinate.kind, &coordinate.pubkey, &coordinate.d_tag);
        self.index
            .coordinates
            .insert(coordinate.key.clone(), coordinate);
        self.save_index((self.options.now)())
    }

    /// Return a previously resolved coordinate and a foreground or background
    /// freshness flag, using the supplied Unix milliseconds or host clock.
    pub fn get_coordinate(
        &self,
        kind: u16,
        pubkey: &str,
        d_tag: &str,
        now: Option<u64>,
        background: bool,
    ) -> Option<(&CachedCoordinate, bool)> {
        let coordinate = self
            .index
            .coordinates
            .get(&coordinate_key(kind, pubkey, d_tag))?;
        let timestamp = now.unwrap_or_else(|| (self.options.now)());
        Some((
            coordinate,
            is_coordinate_fresh(coordinate, timestamp, background),
        ))
    }

    /// Update last-use timestamps for a cached record and all its retained files.
    pub fn touch_aggregate(&mut self, d_tag: &str, hash: &str, now: Option<u64>) -> io::Result<()> {
        let Some(record) = self.index.aggregates.get_mut(&aggregate_key(d_tag, hash)) else {
            return Ok(());
        };
        let timestamp = now.unwrap_or_else(|| (self.options.now)());
        record.last_accessed = timestamp;
        for digest in &record.blob_hashes {
            if let Some(blob) = self.index.blobs.get_mut(digest) {
                blob.last_accessed = timestamp;
            }
        }
        self.save_index(timestamp)
    }

    /// Protect this record from ordinary eviction while the applet is running.
    pub fn mark_aggregate_active(&mut self, d_tag: &str, hash: &str) {
        self.active.insert(aggregate_key(d_tag, hash));
    }

    /// Return this record to normal least-recently-used eviction.
    pub fn release_aggregate_active(&mut self, d_tag: &str, hash: &str) {
        self.active.remove(&aggregate_key(d_tag, hash));
    }

    /// Prune to the host's byte budget. An active record may be evicted only
    /// if the hard budget is exceeded. Errors reach the diagnostic hook.
    pub fn prune(&mut self, now: Option<u64>) {
        if self
            .try_prune(now.unwrap_or_else(|| (self.options.now)()))
            .is_err()
        {
            self.options.diagnostic(Diagnostic::CachePruneFailed);
        }
    }

    fn key(&self, group: &str, value: &str) -> String {
        format!("{}/{group}/{}", self.options.cache_name, component(value))
    }

    fn save_index(&mut self, now: u64) -> io::Result<()> {
        self.index.updated_at = now;
        let key = index_key(&self.options.cache_name);
        serde_json::to_vec(&self.index)
            .map_err(io::Error::from)
            .and_then(|bytes| self.storage.write(&key, &bytes))
    }

    fn store(&mut self, artifact: &VerifiedArtifact, now: u64) -> io::Result<()> {
        let m = artifact.manifest();
        let mut hashes = Vec::with_capacity(m.paths.len());
        for entry in &m.paths {
            let hash = &entry.sha256;
            let bytes = &artifact.files()[&entry.path];
            self.storage.write(&self.key("blob", hash), bytes)?;
            hashes.push(hash.clone());
        }
        let key = aggregate_key(&m.d_tag, &m.aggregate_hash);
        let record = aggregate_record(artifact, &hashes, now);
        self.storage.write(&self.key("aggregate", &key), &record)?;
        let pointer = CachedCoordinate::new(m.kind, &m.pubkey, &m.d_tag, &m.aggregate_hash, now);
        for entry in &m.paths {
            self.index.blobs.insert(
                entry.sha256.clone(),
                NappletBlobIndexEntry {
                    size: artifact.files()[&entry.path].len() as u64,
                    last_accessed: now,
                    ref_count: 0,
                },
            );
        }
        self.index.aggregates.insert(
            key.clone(),
            NappletAggregateIndexEntry {
                key,
                d_tag: m.d_tag.clone(),
                aggregate_hash: m.aggregate_hash.clone(),
                blob_hashes: hashes,
                size: record.len() as u64,
                last_accessed: now,
                coordinate_key: pointer.key.clone(),
            },
        );
        self.index.coordinates.insert(pointer.key.clone(), pointer);
        self.index.rewrite_ref_counts();
        self.save_index(now)?;
        self.prune(Some(now));
        Ok(())
    }

    fn budgets(&mut self) -> (u64, u64, bool) {
        let estimate = self.storage.estimate().unwrap_or_else(|_| {
            self.options
                .diagnostic(Diagnostic::StorageEstimateUnavailable);
            None
        });
        if let Some(estimate) = estimate.filter(|e| e.quota > 0) {
            let hard = (estimate.quota / 5).min(self.options.hard_ceiling_bytes);
            let soft = (estimate.quota / 10)
                .min(self.options.soft_ceiling_bytes)
                .min(hard);
            let pressure = estimate
                .usage
                .is_some_and(|usage| u128::from(usage) * 5 >= u128::from(estimate.quota) * 4);
            (soft, hard, pressure)
        } else {
            let fallback = self.options.unknown_budget_bytes;
            (fallback, fallback, false)
        }
    }

    fn try_prune(&mut self, now: u64) -> io::Result<()> {
        let (soft, hard, pressure) = self.budgets();
        let mut size = self.index.cached_size();
        if size <= soft && !pressure {
            return Ok(());
        }
        size = self.prune_orphans(size, soft)?;
        for key in self.index.eviction_order(&self.active) {
            let budget = if self.active.contains(&key) {
                hard
            } else {
                soft
            };
            if size <= budget {
                break;
            }
            self.storage.delete(&self.key("aggregate", &key))?;
            size = size.saturating_sub(self.index.aggregates[&key].size);
            self.index.aggregates.shift_remove(&key);
        }
        // Like the web cache, reclaim newly orphaned blobs only after the
        // aggregate eviction pass. Shared files survive until the last reference.
        self.prune_orphans(size, 0)?;
        self.save_index(now)
    }

    fn prune_orphans(&mut self, mut size: u64, budget: u64) -> io::Result<u64> {
        self.index.rewrite_ref_counts();
        let orphans: Vec<_> = self
            .index
            .blobs
            .iter()
            .filter(|(_, b)| b.ref_count == 0)
            .map(|(hash, _)| hash.clone())
            .collect();
        for hash in orphans {
            if size <= budget && budget != 0 {
                break;
            }
            size = size.saturating_sub(self.remove_blob(&hash)?);
        }
        Ok(size)
    }

    fn remove_blob(&mut self, hash: &str) -> io::Result<u64> {
        self.storage.delete(&self.key("blob", hash))?;
        Ok(self
            .index
            .blobs
            .shift_remove(hash)
            .map_or(0, |blob| blob.size))
    }

    fn load(&mut self, hash: &str) -> io::Result<Option<Vec<u8>>> {
        let bytes = self.storage.read(&self.key("blob", hash))?;
        if bytes.is_some()
            && let Some(entry) = self.index.blobs.get_mut(hash)
        {
            let now = (self.options.now)();
            entry.last_accessed = now;
            self.save_index(now)?;
        }
        Ok(bytes)
    }
}

impl CacheStorageNappletArtifactCache {
    /// Read candidate bytes and record use. The caller still verifies the hash.
    pub fn read_blob(&mut self, hash: &str) -> Option<Vec<u8>> {
        self.load(hash).unwrap_or_else(|_| {
            self.options.diagnostic(Diagnostic::CacheReadFailed);
            None
        })
    }

    /// Remove invalid bytes and their index entry.
    pub fn delete_blob(&mut self, hash: &str) {
        if self
            .remove_blob(hash)
            .and_then(|_| self.save_index((self.options.now)()))
            .is_err()
        {
            self.options.diagnostic(Diagnostic::CacheDeleteFailed);
        }
    }

    /// Store a complete verified resolution, pruning before a single retry.
    pub fn write_verified_resolution(&mut self, artifact: &VerifiedArtifact) {
        let now = (self.options.now)();
        if self.store(artifact, now).is_err() {
            self.prune(Some(now));
            if self.store(artifact, now).is_err() {
                self.options.diagnostic(Diagnostic::CacheWriteFailed);
            }
        }
    }
}

// Retain direct methods on the concrete cache so callers do not need a
// trait import to use the standard backend. Dynamic caches share that policy.
impl NappletArtifactCache for CacheStorageNappletArtifactCache {
    fn read_blob(&mut self, hash: &str) -> Option<Vec<u8>> {
        self.read_blob(hash)
    }

    fn delete_blob(&mut self, hash: &str) {
        self.delete_blob(hash);
    }

    fn write_verified_resolution(&mut self, artifact: &VerifiedArtifact) {
        self.write_verified_resolution(artifact);
    }

    fn write_coordinate(&mut self, coordinate: CachedCoordinate) -> io::Result<()> {
        self.write_coordinate(coordinate)
    }

    fn get_coordinate(
        &self,
        kind: u16,
        pubkey: &str,
        d_tag: &str,
        now: Option<u64>,
        background: bool,
    ) -> Option<(&CachedCoordinate, bool)> {
        self.get_coordinate(kind, pubkey, d_tag, now, background)
    }

    fn touch_aggregate(&mut self, d_tag: &str, hash: &str, now: Option<u64>) -> io::Result<()> {
        self.touch_aggregate(d_tag, hash, now)
    }

    fn mark_aggregate_active(&mut self, d_tag: &str, hash: &str) {
        self.mark_aggregate_active(d_tag, hash);
    }

    fn release_aggregate_active(&mut self, d_tag: &str, hash: &str) {
        self.release_aggregate_active(d_tag, hash);
    }

    fn prune(&mut self, now: Option<u64>) {
        self.prune(now);
    }
}
