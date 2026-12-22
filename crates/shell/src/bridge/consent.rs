//! Host-only consent for the opt-in behavioral firewall.

use super::ShellBridge;
use crate::{ConsentHandler, Runtime, RuntimeWorker, WorkerError};

impl ShellBridge<Runtime> {
    /// Handle a prompt from `ShellAdapter::legacy_firewall`. This hook updates
    /// future decisions. The triggering request stays denied. The runtime
    /// reports the compatibility warning on first use of the old gate.
    ///
    /// For scoped approvals configure `ShellAdapter::permissions` instead.
    /// The scoped manager ignores legacy consent handlers.
    pub fn register_consent_handler(&mut self, handler: ConsentHandler) {
        self.runtime.register_consent_handler(handler);
    }
}

impl ShellBridge<RuntimeWorker> {
    /// Install a legacy consent callback on the runtime worker before launch.
    /// It runs on the worker thread and cannot grant the triggering request.
    /// As with [`RuntimeWorker::sync_host_state`], a live policy update discards
    /// queued worker inputs and replies from the previous host state.
    pub fn register_consent_handler(&mut self, handler: ConsentHandler) -> Result<(), WorkerError> {
        self.runtime
            .sync_host_state(move |runtime| runtime.register_consent_handler(handler))
    }
}
