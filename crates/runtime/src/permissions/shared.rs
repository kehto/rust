//! Synchronous host decisions. A service may invoke these from another thread.

use super::{
    ApprovalFailure, ApprovalOutcome, ApprovalProgress, ApprovalSignal, PermissionAdmission,
    PermissionAdmissionRequest, PermissionPhase, RuntimePermissions,
};
use crate::authorization::policy_error;
use kehto_firewall::PermissionRequirement;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Identity of a source across asynchronous planning. A policy change can
/// cancel the plan while leaving the same document available for a reply.
pub(crate) struct OperationBinding {
    source: Arc<AtomicBool>,
    generation: Arc<AtomicBool>,
    pub(crate) max_requirements: usize,
}

impl OperationBinding {
    pub(crate) fn capture(
        manager: &Mutex<RuntimePermissions>,
        window_id: &str,
    ) -> ApprovalOutcome<Self> {
        let policy = manager.try_lock().map_err(policy_error)?;
        let source = policy.source(window_id)?;
        Ok(Self {
            source: source.lifetime.clone(),
            generation: source.generation.clone(),
            max_requirements: policy.max_requirements(),
        })
    }

    pub(crate) fn retired(&self) -> bool {
        self.source.load(Ordering::Acquire)
    }

    fn matches(&self, policy: &RuntimePermissions, window_id: &str) -> ApprovalOutcome<bool> {
        if !policy
            .source_marker(window_id)
            .is_some_and(|s| Arc::ptr_eq(&s, &self.source))
        {
            return Ok(false);
        }
        if self.generation.load(Ordering::Acquire) {
            return Err(ApprovalFailure::Cancelled);
        }
        Ok(true)
    }

    pub(crate) fn current(
        &self,
        manager: &Mutex<RuntimePermissions>,
        window_id: &str,
    ) -> ApprovalOutcome<bool> {
        let policy = manager.try_lock().map_err(policy_error)?;
        self.matches(&policy, window_id)
    }

    pub(crate) fn authorize(
        &self,
        manager: &Mutex<RuntimePermissions>,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> ApprovalOutcome<ApprovalSignal> {
        Access::Planned(manager, window_id, self).authorize(
            window_id,
            operation,
            requirements,
            PermissionPhase::Operation,
            None,
        )
    }
}

/// Scope a policy borrow to one coordinator step. In particular, never hold
/// the service's policy mutex while waiting for the host to answer a prompt.
pub(super) enum Access<'a> {
    Direct(&'a mut RuntimePermissions),
    Shared(&'a Mutex<RuntimePermissions>),
    Planned(&'a Mutex<RuntimePermissions>, &'a str, &'a OperationBinding),
}

impl Access<'_> {
    fn with<T>(&mut self, run: impl FnOnce(&mut RuntimePermissions) -> T) -> ApprovalOutcome<T> {
        match self {
            Self::Direct(policy) => Ok(run(policy)),
            Self::Shared(manager) => Ok(run(&mut *manager.try_lock().map_err(policy_error)?)),
            Self::Planned(manager, window_id, binding) => {
                let mut policy = manager.try_lock().map_err(policy_error)?;
                if !binding.matches(&policy, window_id)? {
                    return Err(ApprovalFailure::Cancelled);
                }
                Ok(run(&mut policy))
            }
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
