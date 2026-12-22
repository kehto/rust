//! Runtime hooks backed by one host-owned key/value store.

use indexmap::IndexMap;
use kehto_runtime::{RuntimeAdapter, SnapshotPersistence, StatePersistence};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tempfile::NamedTempFile;

/// Host-only key for the ACL snapshot, shared with the web adapter.
pub const ACL_STORAGE_KEY: &str = "napplet:acl";
/// Host-only key for verified manifest metadata, shared with the web adapter.
pub const MANIFEST_STORAGE_KEY: &str = "napplet:manifest-cache";

struct Snapshot<S> {
    storage: S,
    key: &'static str,
}

impl<S: StatePersistence> SnapshotPersistence for Snapshot<S> {
    fn load(&mut self) -> io::Result<Option<String>> {
        self.storage.get(self.key)
    }

    fn persist(&mut self, data: &str) -> io::Result<()> {
        if data.is_empty() {
            self.storage.remove(self.key)
        } else {
            self.storage.set(self.key, data)
        }
    }
}

/// Adapt a shared storage backend to scoped state, ACL and manifest hooks.
///
/// This sets the state backend and fills in either absent host snapshot hook.
/// The backend must share its records across clones. The runtime scopes every
/// applet key before calling this store. Keep the unscoped store private.
///
/// ```
/// use kehto_shell::{adapt_hooks, MemoryStorage, Runtime, ShellAdapter};
/// let storage = MemoryStorage::default();
/// let runtime = Runtime::new(adapt_hooks(ShellAdapter::default(), storage));
/// assert!(runtime.list_services().is_empty());
/// ```
pub fn adapt_hooks<S>(mut hooks: RuntimeAdapter, storage: S) -> RuntimeAdapter
where
    S: StatePersistence + Clone + 'static,
{
    hooks.acl_persistence.get_or_insert_with(|| {
        Box::new(Snapshot {
            storage: storage.clone(),
            key: ACL_STORAGE_KEY,
        })
    });
    hooks.manifest_persistence.get_or_insert_with(|| {
        Box::new(Snapshot {
            storage: storage.clone(),
            key: MANIFEST_STORAGE_KEY,
        })
    });
    hooks.state_persistence = Box::new(storage);
    hooks
}

type Records = IndexMap<String, String>;

struct Profile {
    directory: PathBuf,
    records: Records,
    // Keep an exclusive writer lease on a separate inode across atomic replacements.
    _lock: File,
}

/// A durable native store for a small, single-owner shell profile.
///
/// Clones share a transaction lock and preserve key insertion order. Each write
/// replaces one JSON file atomically, so a failed write leaves the previous
/// records available. For larger stores implement [`StatePersistence`] over
/// a database. This store holds plaintext, including applet state. Use a
/// private, host-selected directory and keep it outside any served content.
#[derive(Clone)]
pub struct FileStorage(Arc<Mutex<Profile>>);

impl FileStorage {
    /// Open an existing private directory containing `kehto.json` or no data.
    ///
    /// The profile holds `kehto.lock` until the last clone drops. A second
    /// independent open, invalid data or an inaccessible path returns an error.
    /// A host must surface that error before launching any applet.
    pub fn open(directory: impl AsRef<Path>) -> io::Result<Self> {
        let directory = directory.as_ref().canonicalize()?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("kehto.lock"))?;
        lock.try_lock()?;
        let records = match fs::read(directory.join("kehto.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Records::new(),
            Err(error) => return Err(error),
        };
        Ok(Self(Arc::new(Mutex::new(Profile {
            directory,
            records,
            _lock: lock,
        }))))
    }

    fn profile(&self) -> MutexGuard<'_, Profile> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<T>(&mut self, change: impl FnOnce(&mut Records) -> T) -> io::Result<T> {
        let mut profile = self.profile();
        let mut records = profile.records.clone();
        let result = change(&mut records);
        if records != profile.records {
            let mut next = NamedTempFile::new_in(&profile.directory)?;
            serde_json::to_writer(&mut next, &records)?;
            next.as_file().sync_all()?;
            next.persist(profile.directory.join("kehto.json"))?;
            profile.records = records;
        }
        Ok(result)
    }
}

fn bytes(key: &str, value: &str) -> u64 {
    (key.len() as u64).saturating_add(value.len() as u64)
}

fn used(records: &Records, prefix: &str, exclude: &str) -> u64 {
    records
        .iter()
        .filter(|(key, _)| key.starts_with(prefix) && key.as_str() != exclude)
        .fold(0, |sum, (key, value)| sum.saturating_add(bytes(key, value)))
}

impl StatePersistence for FileStorage {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        Ok(self.profile().records.get(key).cloned())
    }

    fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        self.update(|records| {
            records.insert(key.into(), value.into());
        })
    }

    fn remove(&mut self, key: &str) -> io::Result<()> {
        self.update(|records| {
            records.shift_remove(key);
        })
    }

    fn keys(&self, prefix: &str) -> io::Result<Vec<String>> {
        Ok(self
            .profile()
            .records
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect())
    }

    fn clear(&mut self, prefix: &str) -> io::Result<()> {
        self.update(|records| records.retain(|key, _| !key.starts_with(prefix)))
    }

    fn calculate_bytes(&self, prefix: &str, exclude_key: &str) -> io::Result<u64> {
        Ok(used(&self.profile().records, prefix, exclude_key))
    }

    fn set_with_quota(
        &mut self,
        prefix: &str,
        key: &str,
        value: &str,
        quota: u64,
    ) -> io::Result<bool> {
        self.update(|records| {
            if used(records, prefix, key).saturating_add(bytes(key, value)) > quota {
                return false;
            }
            records.insert(key.into(), value.into());
            true
        })
    }
}
