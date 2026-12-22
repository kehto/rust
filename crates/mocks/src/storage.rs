//! Test controls for NAP-STORAGE. The runtime alone derives manifest, artifact
//! and instance namespaces. Tests see fully scoped keys at the adapter boundary.

use kehto_runtime::{MemoryStorage, StatePersistence};
use std::{collections::BTreeMap, io, sync::Arc};

/// Existing host records to restore at creation and reset.
#[derive(Clone, Default)]
pub struct MockStatePersistenceOptions {
    /// Fully scoped key/value pairs in insertion order.
    pub seed: Vec<(String, String)>,
}

/// Host-only access to the mock storage backing all cloned adapters.
#[derive(Clone, Default)]
pub struct MockStatePersistenceControls {
    store: MemoryStorage,
    seed: Arc<[(String, String)]>,
}

impl MockStatePersistenceControls {
    /// Copy the current records into a map for host assertions. Keep this
    /// snapshot private because it may span multiple applets and instances.
    pub fn state(&self) -> BTreeMap<String, String> {
        self.store.snapshot().into_iter().collect()
    }

    /// Restore the seed for all clones in a single replacement.
    pub fn reset(&self) {
        self.store.replace(self.seed.iter().cloned());
    }
}

/// In-memory storage with the runtime's atomic quota checks and mock controls.
#[derive(Clone, Default)]
pub struct MockStatePersistence {
    /// Inspect or restore records even while the runtime owns an adapter clone.
    pub mock: MockStatePersistenceControls,
}

impl MockStatePersistence {
    /// Initialize a fresh store with host records.
    ///
    /// ```
    /// use kehto_mocks::{MockStatePersistence, MockStatePersistenceOptions};
    /// use kehto_runtime::StatePersistence;
    ///
    /// let mut storage = MockStatePersistence::new(MockStatePersistenceOptions {
    ///     seed: vec![("test:draft".into(), "original".into())],
    /// });
    /// storage.set("test:draft", "edited").unwrap();
    /// assert_eq!(storage.mock.state()["test:draft"], "edited");
    /// storage.mock.reset();
    /// assert_eq!(storage.mock.state()["test:draft"], "original");
    /// ```
    pub fn new(options: MockStatePersistenceOptions) -> Self {
        let mock = MockStatePersistenceControls {
            store: MemoryStorage::default(),
            seed: options.seed.into(),
        };
        mock.reset();
        Self { mock }
    }
}

/// Allocate empty storage. For seeded fixtures use [`MockStatePersistence::new`].
pub fn create_mock_state_persistence() -> MockStatePersistence {
    MockStatePersistence::default()
}

impl StatePersistence for MockStatePersistence {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        self.mock.store.get(key)
    }

    fn set(&mut self, key: &str, value: &str) -> io::Result<()> {
        self.mock.store.set(key, value)
    }

    fn remove(&mut self, key: &str) -> io::Result<()> {
        self.mock.store.remove(key)
    }

    fn keys(&self, prefix: &str) -> io::Result<Vec<String>> {
        self.mock.store.keys(prefix)
    }

    fn set_with_quota(
        &mut self,
        prefix: &str,
        key: &str,
        value: &str,
        quota: u64,
    ) -> io::Result<bool> {
        self.mock.store.set_with_quota(prefix, key, value, quota)
    }
}
