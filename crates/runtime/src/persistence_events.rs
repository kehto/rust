//! Observe failed persistence transactions without changing backend behavior.

use crate::{Runtime, SnapshotPersistence};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

/// A host record whose write failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PersistenceStore {
    /// Scoped applet key, including its verified namespace.
    State(String),
    /// Host policy snapshot.
    Acl,
    /// Host manifest cache snapshot.
    Manifest,
}

/// Write operation reported by a persistence backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PersistenceOperation {
    /// Create or replace a record.
    Set,
    /// Delete a record.
    Remove,
}

/// Host-only failure callback. Keys and backend errors can contain sensitive
/// metadata. Keep both off the applet transport and out of public logs.
pub type PersistenceErrorObserver =
    Arc<dyn Fn(PersistenceStore, PersistenceOperation, &io::Error) + Send + Sync>;

impl Runtime {
    /// Add a callback for failed state writes and failed ACL or manifest
    /// snapshots, including writes at shutdown. Reads and quota denials are
    /// silent. Each callback runs synchronously on the runtime thread and
    /// should return promptly without re-entering it.
    pub fn observe_persist_errors(&mut self, observer: PersistenceErrorObserver) {
        self.persistence_events
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(observer);
    }
}

#[derive(Clone, Default)]
pub(crate) struct PersistenceEvents(Arc<Mutex<Vec<PersistenceErrorObserver>>>);

impl PersistenceEvents {
    pub(crate) fn report(
        &self,
        store: PersistenceStore,
        op: PersistenceOperation,
        error: &io::Error,
    ) {
        let observers = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for observer in observers {
            let _ = catch_unwind(AssertUnwindSafe(|| observer(store.clone(), op, error)));
        }
    }

    pub(crate) fn snapshot(
        &self,
        store: PersistenceStore,
        backend: Option<Box<dyn SnapshotPersistence>>,
    ) -> Option<Box<dyn SnapshotPersistence>> {
        Some(Box::new(ObservedSnapshot {
            backend: backend?,
            store,
            events: self.clone(),
        }))
    }
}

struct ObservedSnapshot {
    backend: Box<dyn SnapshotPersistence>,
    store: PersistenceStore,
    events: PersistenceEvents,
}

impl SnapshotPersistence for ObservedSnapshot {
    fn load(&mut self) -> io::Result<Option<String>> {
        self.backend.load()
    }

    fn persist(&mut self, data: &str) -> io::Result<()> {
        self.backend.persist(data).inspect_err(|error| {
            let op = if data.is_empty() {
                PersistenceOperation::Remove
            } else {
                PersistenceOperation::Set
            };
            self.events.report(self.store.clone(), op, error);
        })
    }
}
