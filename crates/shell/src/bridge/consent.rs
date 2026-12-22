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
    ///
    /// To answer from another thread, send only the consent request to
    /// the trusted UI and return `None`. Have the UI call
    /// [`resolve`](crate::ConsentRequest::resolve) once, then poll the host.
    ///
    /// ```
    /// use kehto_shell::{ConsentRequest, ShellBridge};
    /// use std::sync::mpsc::{Receiver, channel};
    ///
    /// fn consent_dialogs(bridge: &mut ShellBridge) -> Receiver<ConsentRequest> {
    ///     let (send, dialogs) = channel();
    ///     bridge.register_consent_handler(Box::new(move |event| {
    ///         let request = event.consent_request()?;
    ///         let _ = send.send(request);
    ///         None
    ///     }));
    ///     dialogs
    /// }
    /// ```
    pub fn register_consent_handler(&mut self, handler: ConsentHandler) {
        self.runtime.register_consent_handler(handler);
    }
}

impl ShellBridge<RuntimeWorker> {
    /// Install a legacy consent callback on the runtime worker before launch.
    /// It runs on the worker thread and cannot grant the triggering request.
    /// Send [`FirewallEvent::consent_request`](crate::FirewallEvent::consent_request)
    /// to the host UI and return `None` to let the worker continue.
    /// As with [`RuntimeWorker::sync_host_state`], a live policy update discards
    /// queued worker inputs and replies from the previous host state.
    pub fn register_consent_handler(&mut self, handler: ConsentHandler) -> Result<(), WorkerError> {
        self.runtime
            .sync_host_state(move |runtime| runtime.register_consent_handler(handler))
    }
}
