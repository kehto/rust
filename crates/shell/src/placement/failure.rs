//! Host diagnostics for native worker placement.

use super::{SERVICE_WORKER_FAILED_WARNING_ID, WorkerError};
use crate::{ACL_STORAGE_KEY, MANIFEST_STORAGE_KEY};
pub use kehto_runtime::PersistenceOperation;
use kehto_runtime::{PersistenceStore, Runtime};
use serde::Serialize;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Stable warning when a worker cannot save a record and no callback was set.
pub const RUNTIME_WORKER_PERSIST_FAILED_WARNING_ID: &str = "KEHTO_RUNTIME_WORKER_PERSIST_FAILED";

/// A storage write rejected by the host's persistence backend.
///
/// This event is private to the host. The key can identify an artifact or
/// instance, and the backend's error can contain private details.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeWorkerPersistFailure {
    /// Host snapshot key or fully scoped applet storage key.
    pub key: String,
    /// Attempted write or removal.
    pub op: PersistenceOperation,
    /// Display text from the failed I/O operation. No value is attached.
    pub error: String,
}

/// A dedicated service that failed to start or lost its worker link.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ServiceWorkerFailure {
    /// Exact registered service name.
    pub name: String,
    /// Setup or link diagnostic. Panic payloads are omitted.
    pub detail: String,
}

/// Called for every failed persistence transaction on the runtime thread.
pub type RuntimeWorkerPersistErrorHandler = Arc<dyn Fn(RuntimeWorkerPersistFailure) + Send + Sync>;

/// Called at most once per failed service link, on a runtime or service thread.
pub type ServiceWorkerFailedHandler = Arc<dyn Fn(ServiceWorkerFailure) + Send + Sync>;

#[derive(Clone)]
struct Callbacks {
    persist: Option<RuntimeWorkerPersistErrorHandler>,
    service: Option<ServiceWorkerFailedHandler>,
}

// The owning end disconnects both callbacks on shutdown, even if a provider
// is still blocked. A callback may be running as the owner disconnects.
#[derive(Clone)]
pub(super) struct Observers(Arc<Mutex<Option<Callbacks>>>);

impl Observers {
    pub(super) fn new(
        runtime: &mut Runtime,
        persist: Option<RuntimeWorkerPersistErrorHandler>,
        service: Option<ServiceWorkerFailedHandler>,
    ) -> Self {
        let observers = Self(Arc::new(Mutex::new(Some(Callbacks { persist, service }))));
        let warned = AtomicBool::new(false);
        let host = observers.clone();
        runtime.observe_persist_errors(Arc::new(move |store, op, error| {
            let Some(callbacks) = host.current() else { return };
            if let Some(report) = &callbacks.persist {
                let key = match store {
                    PersistenceStore::State(key) => key,
                    PersistenceStore::Acl => ACL_STORAGE_KEY.into(),
                    PersistenceStore::Manifest => MANIFEST_STORAGE_KEY.into(),
                };
                report(RuntimeWorkerPersistFailure { key, op, error: error.to_string() });
            } else if !warned.swap(true, Ordering::AcqRel) {
                let _ = writeln!(std::io::stderr().lock(),
                    "[{RUNTIME_WORKER_PERSIST_FAILED_WARNING_ID}] A storage write failed. Set RuntimeWorkerOptions::on_persist_error to receive every failure. Warned once per runtime worker.");
            }
        }));
        observers
    }

    fn current(&self) -> Option<Callbacks> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn close(&self) {
        let _callbacks = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    pub(super) fn setup_failed(&self, name: &str, error: &WorkerError) {
        match error {
            WorkerError::SetupFailed(detail) => self.service_failed(name, detail),
            other => self.service_failed(name, &other.to_string()),
        }
    }

    pub(super) fn service_failed(&self, name: &str, reason: &str) {
        let Some(callbacks) = self.current() else {
            return;
        };
        if let Some(report) = &callbacks.service {
            let failure = ServiceWorkerFailure {
                name: name.into(),
                detail: format!("{SERVICE_WORKER_FAILED_WARNING_ID}: {reason}"),
            };
            let _ = catch_unwind(AssertUnwindSafe(|| report(failure)));
        } else {
            warn_service_failure(name);
        }
    }
}

pub(super) fn warn_service_failure(name: &str) {
    let _ = writeln!(
        std::io::stderr().lock(),
        "[{SERVICE_WORKER_FAILED_WARNING_ID}] Service {name:?} stopped. Restart it before sending more requests. Warned once per service worker."
    );
}
