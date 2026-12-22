//! Synchronous host decisions. A service may invoke these from another thread.

use super::{
    ApprovalFailure, ApprovalOutcome, ApprovalProgress, ApprovalSignal, PermissionAdmission,
    PermissionAdmissionRequest, PermissionPhase, RuntimePermissions,
};
use crate::authorization::policy_error;
use kehto_firewall::PermissionRequirement;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Scope a policy borrow to one coordinator step. In particular, never hold
/// the service's policy mutex while waiting for the host to answer a prompt.
pub(super) enum Access<'a> {
    Direct(&'a mut RuntimePermissions),
    Shared(&'a Mutex<RuntimePermissions>),
}

impl Access<'_> {
    fn with<T>(&mut self, run: impl FnOnce(&mut RuntimePermissions) -> T) -> ApprovalOutcome<T> {
        match self {
            Self::Direct(policy) => Ok(run(policy)),
            Self::Shared(manager) => Ok(run(&mut *manager.try_lock().map_err(policy_error)?)),
        }
    }

    pub(super) fn authorize(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        phase: PermissionPhase,
        lease: Option<Arc<AtomicBool>>,
    ) -> ApprovalOutcome<ApprovalSignal> {
        let (ticket, prompt) = self.with(|policy| {
            let ticket = policy.enqueue(window_id, operation, requirements, phase, lease);
            ticket.map(|ticket| (ticket, policy.prompt.clone()))
        })??;
        // The callback is FnMut. Competing callers can still use existing
        // decisions while a dialog is open, but cannot open a second dialog.
        let callback = prompt
            .as_ref()
            .ok_or(ApprovalFailure::Unavailable)
            .and_then(|slot| slot.try_lock().map_err(policy_error));
        let ready = callback.as_ref().map(|_| ()).map_err(|error| *error);
        let progress = self.with(|policy| policy.poll(&ticket, ready))??;
        match progress {
            ApprovalProgress::Waiting => {
                ticket.cancel();
                Err(ApprovalFailure::Busy)
            }
            ApprovalProgress::Authorized(signal) => Ok(signal),
            ApprovalProgress::Prompt(display) => {
                let mut callback = callback?;
                let answer = catch_unwind(AssertUnwindSafe(|| callback(&display)));
                drop(callback);
                let Ok(answer) = answer else {
                    ticket.cancel();
                    return Err(ApprovalFailure::Unavailable);
                };
                self.with(|policy| policy.answer_approval(&ticket, answer))
                    .inspect_err(|_| ticket.cancel())?
            }
        }
    }

    pub(super) fn admit(
        &mut self,
        window_id: &str,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission> {
        let mut plan = match self
            .with(|policy| policy.plan_admission(window_id, request))
            .ok()?
        {
            Ok(plan) => plan,
            Err(failure) => return Some(failure),
        };
        while let Some(step) = plan.steps.front() {
            let result = self.authorize(
                window_id,
                "interface.admit",
                &step.scopes,
                PermissionPhase::Admission,
                None,
            );
            if let Err(failure) = plan.record(result.map(drop)) {
                return Some(failure);
            }
        }
        self.with(|policy| policy.finish_admission(plan)).ok()
    }
}

impl RuntimePermissions {
    pub(crate) fn authorize_shared(
        manager: &Mutex<Self>,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> ApprovalOutcome<ApprovalSignal> {
        Access::Shared(manager).authorize(
            window_id,
            operation,
            requirements,
            PermissionPhase::Operation,
            None,
        )
    }

    pub(crate) fn authorize_bound(
        manager: &Mutex<Self>,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        lease: Arc<AtomicBool>,
    ) -> ApprovalOutcome<ApprovalSignal> {
        Access::Shared(manager).authorize(
            window_id,
            operation,
            requirements,
            PermissionPhase::Operation,
            Some(lease),
        )
    }

    pub(crate) fn admit_shared(
        manager: &Mutex<Self>,
        window_id: &str,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission> {
        Access::Shared(manager).admit(window_id, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApprovalAnswer, PermissionAdapter, PermissionLifetime, PermissionPrincipal};
    use std::sync::Weak;

    fn register(manager: &mut RuntimePermissions) {
        let hash = "a".repeat(64);
        manager
            .register(
                "reader",
                PermissionPrincipal::Development {
                    target: "http://localhost:5173".into(),
                    artifact_hash: hash.clone(),
                },
                &hash,
            )
            .unwrap();
    }

    fn approve(manager: &Mutex<RuntimePermissions>) -> ApprovalOutcome<ApprovalSignal> {
        RuntimePermissions::authorize_shared(
            manager,
            "reader",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
    }

    #[test]
    fn re_registration_during_a_prompt_cannot_attach_the_answer_to_the_new_source() {
        let manager = Arc::new_cyclic(|weak: &Weak<Mutex<RuntimePermissions>>| {
            let host = weak.clone();
            let mut permissions = RuntimePermissions::new(PermissionAdapter {
                prompt: Some(Box::new(move |_| {
                    let manager = host.upgrade().unwrap();
                    register(&mut manager.try_lock().unwrap());
                    ApprovalAnswer::Allow(PermissionLifetime::Session)
                })),
                ..Default::default()
            })
            .unwrap();
            register(&mut permissions);
            Mutex::new(permissions)
        });
        assert_eq!(approve(&manager).unwrap_err(), ApprovalFailure::Cancelled);
        let policy = manager.try_lock().unwrap();
        assert!(policy.is_source_active("reader"));
        assert!(policy.grants().is_empty());
    }

    #[test]
    fn lock_contention_is_retriable_but_poison_is_unavailable() {
        let mut policy = RuntimePermissions::new(PermissionAdapter::default()).unwrap();
        register(&mut policy);
        let manager = Mutex::new(policy);
        let held = manager.lock().unwrap();
        assert_eq!(approve(&manager).unwrap_err(), ApprovalFailure::Busy);
        drop(held);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                let _guard = manager.lock().unwrap();
                panic!("interrupted policy update")
            }))
            .is_err()
        );
        assert_eq!(approve(&manager).unwrap_err(), ApprovalFailure::Unavailable);
    }
}
