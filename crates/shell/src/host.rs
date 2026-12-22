//! Runtime operations needed by the shell, independent of thread placement.

use crate::RuntimePlacement;
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, ApprovalFailure, Delivery, DocumentAdmissionTicket,
    Identity, PermissionAdmission, PermissionAdmissionRequest, PermissionPrincipal, Runtime,
    SessionEntry, SessionToken,
};
use serde_json::Value;

/// Transport-neutral connection to a Kehto runtime.
///
/// Use [`Runtime`] directly or place it on a worker. If implementing another
/// transport, preserve operation order and use a distinct `SessionToken` for
/// every successful handoff. Failure of an authorization check must deny access.
/// A channel failure must make [`Self::is_available`] return false.
pub trait ShellRuntime {
    /// Where this kernel runs.
    fn runtime_placement(&self) -> RuntimePlacement;
    /// False after a failed or disconnected worker.
    fn is_available(&self) -> bool;
    /// Whether launch and operation approvals are configured.
    fn has_permissions(&self) -> bool;
    /// Resolve launch requirements against this verified principal.
    fn prepare_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission>;
    /// Validate a provisional grant before releasing HTML to an asynchronous mount.
    fn check_admission(
        &mut self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> Result<bool, ApprovalFailure>;
    /// Cancel only the uncommitted admission for this document.
    fn cancel_admission(&mut self, window_id: &str, admission: &PermissionAdmission);
    /// Commit an admission if this principal, grant set and generation are still current.
    fn register_admitted_session(
        &mut self,
        entry: SessionEntry,
        admission: &PermissionAdmission,
    ) -> Option<SessionToken>;
    /// Register a verified session when the host uses direct grants.
    fn register_session(&mut self, entry: SessionEntry) -> Option<SessionToken>;
    /// Dispatch an inbound message from its authenticated port.
    fn handle_bound_message(&mut self, token: &SessionToken, message: &Value) -> Vec<Delivery> {
        self.try_handle_bound_message(token, message)
            .unwrap_or_default()
    }
    /// Dispatch unless policy checks are temporarily busy. Return
    /// [`ApprovalFailure::Busy`] only when no operation or side effect began.
    fn try_handle_bound_message(
        &mut self,
        token: &SessionToken,
        message: &Value,
    ) -> Result<Vec<Delivery>, ApprovalFailure>;
    /// Recheck the registration and its permission lifetime.
    fn is_current(&self, token: &SessionToken) -> bool;
    /// Is this registration still live? A busy policy never authorizes an
    /// operation, but an unrelated host prompt must not destroy the session.
    fn is_live(&self, token: &SessionToken) -> bool;
    /// Release only the registration matching this exact token.
    fn destroy_bound_window(&mut self, token: &SessionToken) -> bool;
    /// Names registered in the live routing table.
    fn list_services(&self) -> Vec<String>;
    /// Whether the current ACL blocks this identity.
    fn is_blocked(&self, identity: &Identity) -> bool;
    /// Collect late replies and queued pushes.
    fn drain_deliveries(&mut self) -> Vec<Delivery>;
    /// Check the target's grants before a host-initiated push.
    fn send_to_eligible_napplet(&mut self, window_id: &str, message: &Value) -> Option<Delivery>;
    /// Send an event to matching runtime subscriptions.
    fn inject_event(&mut self, topic: &str, payload: &Value) -> Vec<Delivery>;
    /// Retire the runtime, flush host stores and tear down worker resources.
    fn destroy(&mut self);
}

impl ShellRuntime for Runtime {
    fn runtime_placement(&self) -> RuntimePlacement {
        RuntimePlacement::Main
    }

    fn is_available(&self) -> bool {
        !self.is_destroyed()
    }

    fn has_permissions(&self) -> bool {
        Runtime::has_permissions(self)
    }

    fn prepare_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission> {
        Runtime::prepare_admission_for(self, window_id, identity, principal, request)
    }

    fn check_admission(
        &mut self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> Result<bool, ApprovalFailure> {
        Runtime::check_admission(self, window_id, principal, admission)
    }

    fn cancel_admission(&mut self, window_id: &str, admission: &PermissionAdmission) {
        Runtime::cancel_admission(self, window_id, admission);
    }

    fn register_admitted_session(
        &mut self,
        entry: SessionEntry,
        admission: &PermissionAdmission,
    ) -> Option<SessionToken> {
        Runtime::register_admitted_session(self, entry, admission)
    }

    fn register_session(&mut self, entry: SessionEntry) -> Option<SessionToken> {
        if self.session_registry().is_registered(&entry.window_id) {
            return None;
        }
        Some(Runtime::register_session(self, entry))
    }

    fn try_handle_bound_message(
        &mut self,
        token: &SessionToken,
        message: &Value,
    ) -> Result<Vec<Delivery>, ApprovalFailure> {
        Runtime::try_handle_bound_message(self, token, message)
    }

    fn is_current(&self, token: &SessionToken) -> bool {
        Runtime::is_current(self, token)
    }

    fn is_live(&self, token: &SessionToken) -> bool {
        Runtime::is_live(self, token)
    }

    fn destroy_bound_window(&mut self, token: &SessionToken) -> bool {
        Runtime::destroy_bound_window(self, token)
    }

    fn list_services(&self) -> Vec<String> {
        Runtime::list_services(self)
    }

    fn is_blocked(&self, identity: &Identity) -> bool {
        Runtime::is_blocked(self, identity)
    }

    fn drain_deliveries(&mut self) -> Vec<Delivery> {
        Runtime::drain_deliveries(self)
    }

    fn send_to_eligible_napplet(&mut self, window_id: &str, message: &Value) -> Option<Delivery> {
        Runtime::send_to_eligible_napplet(self, window_id, message)
    }

    fn inject_event(&mut self, topic: &str, payload: &Value) -> Vec<Delivery> {
        Runtime::inject_event(self, topic, payload)
    }

    fn destroy(&mut self) {
        Runtime::destroy(self);
    }
}

/// Runtime support for event loops that display launch prompts asynchronously.
///
/// The runtime retains the authenticated identity and the exact operation
/// scopes. A ticket must only be settled on the runtime that issued it.
pub trait AdmissionRuntime: ShellRuntime {
    /// Start a launch decision. This must not block waiting for the user.
    fn begin_document_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>>;
    /// Recheck a waiting prompt or collect a cancellation.
    fn poll_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>>;
    /// Return a host decision for the existing runtime-owned prompt.
    fn answer_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
        answer: ApprovalAnswer,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>>;
}

impl AdmissionRuntime for Runtime {
    fn begin_document_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        Runtime::begin_document_admission(self, window_id, identity, principal, request)
    }

    fn poll_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        Runtime::poll_document_admission(self, ticket)
    }

    fn answer_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
        answer: ApprovalAnswer,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        Runtime::answer_document_admission(self, ticket, answer)
    }
}
