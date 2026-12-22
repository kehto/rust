use super::admission::AdmissionPlan;
use super::{
    ApprovalAnswer, ApprovalProgress, ApprovalPrompt, ApprovalTicket, PermissionAdmission,
    PermissionAdmissionRequest, PermissionPhase, RuntimePermissions,
};
use std::sync::{Arc, Weak};

/// An outstanding launch decision. Keep this on the host side while the UI is open.
///
/// Answering or polling consumes the previous ticket. Dropping it abandons its
/// queue slot on the next queue check. The host still retires a cancelled window.
pub struct AdmissionTicket {
    plan: Box<AdmissionPlan>,
    approval: ApprovalTicket,
}

impl AdmissionTicket {
    pub(super) fn owner(&self) -> Weak<()> {
        Arc::downgrade(&self.approval.owner)
    }

    /// Which provisional window this decision belongs to.
    pub fn window_id(&self) -> &str {
        &self.plan.window_id
    }

    /// Withdraw this launch decision. A later poll reports cancellation.
    pub fn cancel(&self) {
        self.approval.cancel();
    }
}

/// One step in a launch decision. The host can release its runtime lock at each step.
pub enum AdmissionProgress<T = AdmissionTicket> {
    /// Another equivalent request owns the prompt. Poll once it settles.
    Waiting(T),
    /// Render this prompt outside the permission lock. Send only the decision back.
    Prompt {
        /// Handle bound to this exact registration and set of scopes.
        ticket: T,
        /// Display data. Editing it cannot change the scopes the answer applies to.
        prompt: ApprovalPrompt,
    },
    /// A final decision. Only an admitted and still-current result can authorize injection.
    Complete(PermissionAdmission),
}

impl RuntimePermissions {
    /// Begin launch admission without invoking the synchronous prompt hook.
    ///
    /// The caller can display each [`AdmissionProgress::Prompt`] from its own event
    /// loop. Return an answer through [`Self::answer_admission`] or recheck a waiting
    /// ticket through [`Self::poll_admission`]. A host timer can call
    /// [`Self::expire_pending`] to dismiss a silent prompt.
    ///
    /// ```
    /// use kehto_runtime::{AdmissionProgress, ApprovalAnswer, PermissionAdapter,
    ///     PermissionAdmissionRequest, PermissionLifetime, PermissionPrincipal, RuntimePermissions};
    /// let mut manager = RuntimePermissions::new(PermissionAdapter::default())?;
    /// let hash = "a".repeat(64);
    /// manager.register("reader", PermissionPrincipal::Development {
    ///     target: "http://localhost:5173".into(), artifact_hash: hash.clone()
    /// }, &hash)?;
    /// let request = PermissionAdmissionRequest {
    ///     required: vec!["theme".into()], available: vec!["theme".into()],
    ///     ..Default::default()
    /// };
    /// if let AdmissionProgress::Prompt { ticket, prompt } = manager.begin_admission("reader", &request) {
    ///     assert_eq!(prompt.missing[0].domain, "theme");
    ///     // The UI can retain the ticket while awaiting the user's choice.
    ///     let answer = ApprovalAnswer::Allow(PermissionLifetime::Session);
    ///     let next = manager.answer_admission(ticket, answer);
    ///     assert!(matches!(next, AdmissionProgress::Complete(result) if result.is_admitted()));
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn begin_admission(
        &mut self,
        window_id: &str,
        request: &PermissionAdmissionRequest,
    ) -> AdmissionProgress {
        match self.plan_admission(window_id, request) {
            Ok(plan) => self.advance_admission(Box::new(plan), None, None),
            Err(failure) => AdmissionProgress::Complete(failure),
        }
    }

    /// Recheck a queued decision, or re-read a visible prompt without charging it again.
    pub fn poll_admission(&mut self, ticket: AdmissionTicket) -> AdmissionProgress {
        self.advance_admission(ticket.plan, Some(ticket.approval), None)
    }

    /// Apply a single answer and progress until the next prompt or the final decision.
    pub fn answer_admission(
        &mut self,
        ticket: AdmissionTicket,
        answer: ApprovalAnswer,
    ) -> AdmissionProgress {
        self.advance_admission(ticket.plan, Some(ticket.approval), Some(answer))
    }

    fn advance_admission(
        &mut self,
        mut plan: Box<AdmissionPlan>,
        mut active: Option<ApprovalTicket>,
        mut answer: Option<ApprovalAnswer>,
    ) -> AdmissionProgress {
        while let Some(step) = plan.steps.front() {
            let approval = active.take().map_or_else(
                || {
                    self.enqueue(
                        &plan.window_id,
                        "interface.admit",
                        &step.scopes,
                        PermissionPhase::Admission,
                        None,
                    )
                },
                Ok,
            );
            let outcome = match approval {
                Err(failure) => Err(failure),
                Ok(approval) => {
                    let progress = match answer.take() {
                        Some(choice) => self
                            .answer_approval(&approval, choice)
                            .map(ApprovalProgress::Authorized),
                        None => self.poll_approval(&approval),
                    };
                    match progress {
                        Ok(ApprovalProgress::Prompt(prompt)) => {
                            return AdmissionProgress::Prompt {
                                ticket: AdmissionTicket { plan, approval },
                                prompt,
                            };
                        }
                        Ok(ApprovalProgress::Waiting) => {
                            return AdmissionProgress::Waiting(AdmissionTicket { plan, approval });
                        }
                        Ok(ApprovalProgress::Authorized(_)) => Ok(()),
                        Err(error) => Err(error),
                    }
                }
            };
            if let Err(failure) = plan.record(outcome) {
                return AdmissionProgress::Complete(failure);
            }
        }
        AdmissionProgress::Complete(self.finish_admission(*plan))
    }
}
