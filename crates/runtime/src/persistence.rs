//! Storage hooks keep host policy and catalog data separate from applet state.

use indexmap::IndexMap;
use std::io;
use std::sync::{Arc, Mutex};

/// One host-owned record. ACL and manifest snapshots must use separate records.
pub trait SnapshotPersistence: Send {
    /// Read a previously persisted snapshot. An absent value has no history.
    fn load(&mut self) -> io::Result<Option<String>>;
    /// Commit a complete snapshot. An empty string clears the record.
    fn persist(&mut self, data: &str) -> io::Result<()>;
}

pub use SnapshotPersistence as AclPersistence;
pub use SnapshotPersistence as ManifestPersistence;

/// Applet state backend. Keys are already scoped by the runtime. Never expose
/// this backend to applet scripts. Concurrent backends should override
/// [`Self::set_with_quota`] to check and write in the same transaction.
pub trait StatePersistence: Send {
    /// Read one scoped key.
    fn get(&self, scoped_key: &str) -> io::Result<Option<String>>;
    /// Store the exact text. Never interpret stored values as code.
    fn set(&mut self, scoped_key: &str, value: &str) -> io::Result<()>;
    /// Delete one scoped key. A missing key is a successful no-op.
    fn remove(&mut self, scoped_key: &str) -> io::Result<()>;
    /// Return full scoped keys starting with the given prefix.
    fn keys(&self, prefix: &str) -> io::Result<Vec<String>>;
    /// Clear a namespace.
    fn clear(&mut self, prefix: &str) -> io::Result<()> {
        for key in self.keys(prefix)? {
            if key.starts_with(prefix) {
                self.remove(&key)?;
            }
        }
        Ok(())
    }
    /// Return the total UTF-8 byte cost, excluding only the replaced scoped key.
    fn calculate_bytes(&self, prefix: &str, exclude_key: &str) -> io::Result<u64> {
        let mut bytes = 0u64;
        for key in self.keys(prefix)? {
            if key != exclude_key
                && key.starts_with(prefix)
                && let Some(value) = self.get(&key)?
            {
                bytes = bytes.saturating_add(byte_cost(&key, &value));
            }
        }
        Ok(bytes)
    }
    /// Return false without writing when the aggregate budget would be exceeded.
    fn set_with_quota(
        &mut self,
        prefix: &str,
        key: &str,
        value: &str,
        quota: u64,
    ) -> io::Result<bool> {
        if self
            .calculate_bytes(prefix, key)?
            .saturating_add(byte_cost(key, value))
            > quota
        {
            return Ok(false);
        }
        self.set(key, value)?;
        Ok(true)
    }
}

fn byte_cost(key: &str, value: &str) -> u64 {
    (key.len() as u64).saturating_add(value.len() as u64)
}

/// An in-process store. Clones share data across remounts and runtime instances.
/// Choose a durable [`StatePersistence`] implementation to survive a host restart.
#[derive(Clone, Default)]
pub struct MemoryStorage {
    data: Arc<Mutex<IndexMap<String, String>>>,
}

impl MemoryStorage {
    /// Copy all scoped keys and values in insertion order. This host-only
    /// snapshot may include several applets and must stay off the NAP port.
    pub fn snapshot(&self) -> Vec<(String, String)> {
        self.lock()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    /// Atomically replace the complete store for every clone, for example to
    /// restore a trusted fixture. This bypasses per-request quota checks.
    pub fn replace(&self, entries: impl IntoIterator<Item = (String, String)>) {
        let next = entries.into_iter().collect();
        *self.lock() = next;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, IndexMap<String, String>> {
        self.data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl StatePersistence for MemoryStorage {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        Ok(self.lock().get(key).cloned())
    }

    fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        self.lock().insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn remove(&mut self, key: &str) -> io::Result<()> {
        self.lock().shift_remove(key);
        Ok(())
    }

    fn keys(&self, prefix: &str) -> io::Result<Vec<String>> {
        Ok(self
            .lock()
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect())
    }

    fn set_with_quota(
        &mut self,
        prefix: &str,
        key: &str,
        value: &str,
        quota: u64,
    ) -> io::Result<bool> {
        let mut data = self.lock();
        let size = data
            .iter()
            .filter(|(k, _)| k.starts_with(prefix) && k.as_str() != key)
            .fold(byte_cost(key, value), |size, (k, v)| {
                size.saturating_add(byte_cost(k, v))
            });
        if size > quota {
            return Ok(false);
        }
        data.insert(key.to_owned(), value.to_owned());
        Ok(true)
    }
}

impl Default for Box<dyn StatePersistence> {
    fn default() -> Self {
        Box::new(MemoryStorage::default())
    }
}
