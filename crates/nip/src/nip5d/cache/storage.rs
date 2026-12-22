use std::{
    collections::BTreeMap,
    io,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

/// Namespace for the v1 Kehto artifact cache.
pub const NAPPLET_ARTIFACT_CACHE_NAME: &str = "kehto:napplet-artifacts:v1";
const MIB: u64 = 1024 * 1024;

/// Host storage estimate, in bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageEstimate {
    /// Available quota for this origin or host profile.
    pub quota: u64,
    /// Current usage across that profile, when available.
    pub usage: Option<u64>,
}

/// Host-selected persistent or in-memory storage. Keys are opaque, namespaced
/// strings. Bind them as database keys and never interpret them as file paths.
/// One cache instance should own a namespace at a time.
pub trait CacheStorage: Send {
    /// Read stored bytes or report a miss.
    fn read(&mut self, key: &str) -> io::Result<Option<Vec<u8>>>;
    /// Replace a value atomically.
    fn write(&mut self, key: &str, bytes: &[u8]) -> io::Result<()>;
    /// Delete a key. Deleting a missing key succeeds.
    fn delete(&mut self, key: &str) -> io::Result<()>;
    /// Current storage pressure. Unknown quota uses the configured fallback budget.
    fn estimate(&mut self) -> io::Result<Option<StorageEstimate>> {
        Ok(None)
    }
}

/// Process-local storage useful to hosts without a persistence requirement.
#[derive(Default)]
pub struct MemoryCacheStorage(BTreeMap<String, Vec<u8>>);

impl CacheStorage for MemoryCacheStorage {
    fn read(&mut self, key: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.get(key).cloned())
    }

    fn write(&mut self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.insert(key.into(), bytes.to_vec());
        Ok(())
    }

    fn delete(&mut self, key: &str) -> io::Result<()> {
        self.0.remove(key);
        Ok(())
    }
}

/// Nonfatal storage failures. No signed payloads are passed to diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NappletCacheDiagnostic {
    /// A storage or index read failed during initialization.
    CacheOpenFailed,
    /// A cached read failed. The resolver can fetch again.
    CacheReadFailed,
    /// An update failed after the configured retry.
    CacheWriteFailed,
    /// An invalid blob could not be removed.
    CacheDeleteFailed,
    /// Eviction could not complete.
    CachePruneFailed,
    /// The storage backend could not provide a quota.
    StorageEstimateUnavailable,
}

/// Storage policy for [`super::open_napplet_artifact_cache`].
/// Use [`Self::new`] with a storage implementation to enable caching.
pub struct OpenNappletArtifactCacheOptions {
    /// A host adapter. Absent storage selects network-only loading.
    pub cache_storage: Option<Box<dyn CacheStorage>>,
    /// Namespace shared between successive opens of this host profile.
    pub cache_name: String,
    /// Use network-only loading if estimates are unavailable at open time.
    pub require_storage_estimate: bool,
    /// Budget in bytes when storage quota is unknown.
    pub unknown_budget_bytes: u64,
    /// Maximum soft budget. The cache uses up to 10% of known quota.
    pub soft_ceiling_bytes: u64,
    /// Maximum budget with active pins. Up to 20% of known quota.
    pub hard_ceiling_bytes: u64,
    /// Host clock in Unix milliseconds.
    pub now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Optional host diagnostic hook.
    pub on_diagnostic: Option<Arc<dyn Fn(NappletCacheDiagnostic) + Send + Sync>>,
}

impl Default for OpenNappletArtifactCacheOptions {
    fn default() -> Self {
        Self {
            cache_storage: None,
            cache_name: NAPPLET_ARTIFACT_CACHE_NAME.into(),
            require_storage_estimate: false,
            unknown_budget_bytes: 32 * MIB,
            soft_ceiling_bytes: 128 * MIB,
            hard_ceiling_bytes: 256 * MIB,
            now: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64
            }),
            on_diagnostic: None,
        }
    }
}

impl OpenNappletArtifactCacheOptions {
    /// Select a storage backend with the same default budgets as Kehto web.
    pub fn new(storage: impl CacheStorage + 'static) -> Self {
        Self {
            cache_storage: Some(Box::new(storage)),
            ..Default::default()
        }
    }

    pub(super) fn diagnostic(&self, diagnostic: NappletCacheDiagnostic) {
        if let Some(handler) = &self.on_diagnostic {
            handler(diagnostic);
        }
    }
}
