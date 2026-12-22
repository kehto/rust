//! Inspect placement without handing an embedding framework a worker handle.

use super::{MediaPort, RuntimeWorker, RuntimeWorkerStats, ServiceWorkerStats, WorkerError};
use crate::ShellBridge;
use kehto_runtime::Runtime;
use std::collections::BTreeMap;

impl ShellBridge<RuntimeWorker> {
    /// Return the current worker snapshot. A disconnected link has no statistics.
    pub fn get_runtime_worker_stats(&self) -> Option<RuntimeWorkerStats> {
        self.runtime().get_runtime_worker_stats()
    }

    /// Return statistics by dedicated service name.
    pub fn get_service_worker_stats(&self) -> BTreeMap<String, ServiceWorkerStats> {
        self.runtime().get_service_worker_stats()
    }

    /// Move a named media port to the runtime or a service thread.
    pub fn attach_media_port(
        &self,
        target: &str,
        name: impl Into<String>,
        port: MediaPort,
    ) -> Result<(), WorkerError> {
        self.runtime().attach_media_port(target, name, port)
    }
}

impl ShellBridge<Runtime> {
    /// An in-thread runtime has no runtime worker.
    pub fn get_runtime_worker_stats(&self) -> Option<RuntimeWorkerStats> {
        None
    }

    /// In-thread placement has no dedicated service threads.
    pub fn get_service_worker_stats(&self) -> BTreeMap<String, ServiceWorkerStats> {
        BTreeMap::new()
    }

    /// In-thread adapters can use their host media channel directly.
    pub fn attach_media_port(
        &self,
        _target: &str,
        _name: impl Into<String>,
        _port: MediaPort,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::MediaRequiresWorker)
    }
}
