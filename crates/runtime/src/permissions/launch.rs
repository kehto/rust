//! Bind host-driven startup prompts to one provisional document until registration.

use super::{
    AdmissionProgress, AdmissionTicket, ApprovalAnswer, PermissionAdmissionRequest,
    RuntimePermissions,
};
use crate::{Identity, PermissionPrincipal, Runtime};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

pub(super) struct Preparation {
    pub identity: Identity,
    // Set only while a startup ticket is outside the runtime.
    owner: Option<Weak<()>>,
}

/// A pending decision for a specific window and host-verified identity.
///
/// Pass this back to the same runtime. A replacement launch, an ACL block or
/// a closed runtime makes the ticket stale. Dropping it abandons the provisional
/// source at the next queue sweep, including [timer sweeps](RuntimePermissions::expire_pending).
pub struct DocumentAdmissionTicket {
    ticket: AdmissionTicket,
    owner: Arc<()>,
}

impl DocumentAdmissionTicket {
    /// The window ID selected by the host for the provisional document.
    pub fn window_id(&self) -> &str {
        self.ticket.window_id()
    }

    /// Withdraw this decision. Poll immediately to release the provisional source.
    pub fn cancel(&self) {
        self.ticket.cancel();
    }
}

impl RuntimePermissions {
    pub(crate) fn pin_preparation(&mut self, window_id: &str, identity: &Identity) {
        self.preparations.insert(
            window_id.into(),
            Preparation {
                identity: identity.clone(),
                owner: None,
            },
        );
    }

    pub(crate) fn finish_preparation(&mut self, window_id: &str) {
        self.preparations.remove(window_id);
    }

    pub(crate) fn cancel_preparations_for(&mut self, identity: &Identity) -> Vec<String> {
        let windows: Vec<_> = self
            .preparations
            .iter()
            .filter(|(_, pending)| &pending.identity == identity)
            .map(|(window, _)| window.clone())
            .collect();
        for window in &windows {
            self.retire(window);
        }
        windows
    }

    pub(super) fn expire_preparations(&mut self) {
        let abandoned: Vec<_> = self
            .preparations
            .iter()
            .filter(|(window, pending)| {
                pending.owner.as_ref().is_some_and(|owner| {
                    owner.strong_count() == 0
                        || !self.pending.iter().any(|entry| entry.window_id == **window)
                })
            })
            .map(|(window, _)| window.clone())
            .collect();
        for window in abandoned {
            self.retire(&window);
        }
    }

    fn issue_document_ticket(&mut self, ticket: AdmissionTicket) -> DocumentAdmissionTicket {
        let owner = Arc::new(());
        self.preparations
            .get_mut(ticket.window_id())
            .expect("pinned launch")
            .owner = Some(Arc::downgrade(&owner));
        DocumentAdmissionTicket { ticket, owner }
    }

    fn document_progress(
        &mut self,
        pending: &mut BTreeMap<String, PermissionPrincipal>,
        window_id: &str,
        progress: AdmissionProgress,
    ) -> AdmissionProgress<DocumentAdmissionTicket> {
        match progress {
            AdmissionProgress::Prompt { ticket, prompt } => AdmissionProgress::Prompt {
                ticket: self.issue_document_ticket(ticket),
                prompt,
            },
            AdmissionProgress::Waiting(ticket) => {
                AdmissionProgress::Waiting(self.issue_document_ticket(ticket))
            }
            AdmissionProgress::Complete(result) => {
                if result.is_admitted() {
                    pending.insert(window_id.into(), self.sources[window_id].principal.clone());
                } else {
                    self.retire(window_id);
                }
                AdmissionProgress::Complete(result)
            }
        }
    }
}

impl Runtime {
    /// Start a host-driven launch, with the ACL identity verified before showing any UI.
    ///
    /// The host can render each prompt after releasing its runtime lock. Accept only a
    /// completed, admitted result and use [`Self::register_admitted_session`] before
    /// delivering messages to the document. For an abandoned completed result, call
    /// [`Self::cancel_admission`]. An unavailable runtime, blocked or mismatched identity,
    /// or already registered window returns `None` and never opens a prompt.
    ///
    /// ```
    /// use kehto_runtime::{AdmissionProgress, ApprovalAnswer, PermissionAdapter,
    ///     PermissionAdmissionRequest, PermissionLifetime, Runtime, RuntimeAdapter,
    ///     RuntimePermissions, SessionEntry};
    /// let mut runtime = Runtime::new(RuntimeAdapter {
    ///     permissions: Some(RuntimePermissions::new(PermissionAdapter::default())?),
    ///     ..Default::default()
    /// });
    /// let entry = SessionEntry::new("reader", "feed", "a".repeat(64))
    ///     .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)))
    ///     .with_domains(["theme"]);
    /// let request = PermissionAdmissionRequest {
    ///     required: vec!["theme".into()], available: vec!["theme".into()],
    ///     ..Default::default()
    /// };
    /// let decision = runtime.begin_document_admission(&entry.window_id, &entry.identity(),
    ///     entry.permission_principal.clone().unwrap(), &request);
    /// if let Some(AdmissionProgress::Prompt { ticket, prompt }) = decision {
    ///     assert_eq!(prompt.missing[0].domain, "theme");
    ///     let answer = ApprovalAnswer::Allow(PermissionLifetime::Session);
    ///     if let Some(AdmissionProgress::Complete(admission)) = runtime.answer_document_admission(ticket, answer) {
    ///         let token = runtime.register_admitted_session(entry, &admission).unwrap();
    ///         assert!(runtime.is_current(&token));
    ///     }
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn begin_document_admission(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        if self.destroyed || self.sessions.is_registered(window_id) || self.is_blocked(identity) {
            return None;
        }
        let mut policy = self.permissions.as_ref()?.lock().ok()?;
        self.pending.remove(window_id);
        policy.register(window_id, principal, &identity.hash).ok()?;
        policy.pin_preparation(window_id, identity);
        let progress = policy.begin_admission(window_id, request);
        Some(policy.document_progress(&mut self.pending, window_id, progress))
    }

    /// Poll a queued or visible launch. A stale ticket returns `None`.
    pub fn poll_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        self.continue_document_admission(ticket, None)
    }

    /// Apply the user's choice. Recheck the launch owner before installing any grant.
    pub fn answer_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
        answer: ApprovalAnswer,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        self.continue_document_admission(ticket, Some(answer))
    }

    fn continue_document_admission(
        &mut self,
        ticket: DocumentAdmissionTicket,
        answer: Option<ApprovalAnswer>,
    ) -> Option<AdmissionProgress<DocumentAdmissionTicket>> {
        let window_id = ticket.window_id().to_owned();
        let mut policy = self.permissions.as_ref()?.lock().ok()?;
        let preparation = policy.preparations.get_mut(&window_id)?;
        if !preparation
            .owner
            .as_ref()?
            .ptr_eq(&Arc::downgrade(&ticket.owner))
        {
            return None;
        }
        preparation.owner = None;
        let progress = match answer {
            Some(choice) => policy.answer_admission(ticket.ticket, choice),
            None => policy.poll_admission(ticket.ticket),
        };
        Some(policy.document_progress(&mut self.pending, &window_id, progress))
    }
}
