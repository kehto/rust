//! Synchronous host decisions. A service may invoke these from another thread.

use super::{
    ApprovalFailure, ApprovalOutcome, ApprovalProgress, ApprovalSignal, CancellationSource,
    PermissionAdmission, PermissionAdmissionRequest, PermissionPhase, RuntimePermissions,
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
    generation: Arc<CancellationSource>,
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
        if self.generation.cancelled() {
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
        lease: Option<Arc<CancellationSource>>,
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
                display.signal.check()?;
                let answer = catch_unwind(AssertUnwindSafe(|| callback(&display)));
                drop(callback);
                // Cancellation can wake the dialog while the cancelling
                // thread still owns the policy lock. Its answer is stale.
                display.signal.check()?;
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
        lease: Arc<CancellationSource>,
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

    fn approve_service(
        manager: &Mutex<RuntimePermissions>,
        lease: Arc<CancellationSource>,
    ) -> ApprovalOutcome<ApprovalSignal> {
        RuntimePermissions::authorize_bound(
            manager,
            "reader",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
            lease,
        )
    }

    #[test]
    fn a_detached_service_cannot_spend_the_replacements_last_token() {
        use kehto_rate_limit::{RateLimitAction, create_rate_limiter, default_rate_limit_config};
        let mut budget = default_rate_limit_config();
        budget.capacity = 1.0;
        budget.action = RateLimitAction::Block;
        let mut policy = RuntimePermissions::new(PermissionAdapter {
            now: Box::new(|| 0),
            rate_limiter: Some(Box::new(create_rate_limiter(budget).unwrap())),
            prompt: Some(Box::new(|_| {
                ApprovalAnswer::Allow(PermissionLifetime::Once)
            })),
            ..Default::default()
        })
        .unwrap();
        register(&mut policy);
        let manager = Mutex::new(policy);
        let retired = Arc::new(CancellationSource::default());
        retired.cancel();
        assert_eq!(
            approve_service(&manager, retired).unwrap_err(),
            ApprovalFailure::Cancelled
        );
        assert!(approve_service(&manager, Arc::default()).is_ok());
        assert_eq!(
            approve_service(&manager, Arc::default()).unwrap_err(),
            ApprovalFailure::Busy
        );
    }

    #[test]
    fn service_withdrawal_during_a_focus_check_cannot_start_a_dialog() {
        use kehto_rate_limit::{create_rate_limiter, default_rate_limit_config};
        for on_prompt in [false, true] {
            let lease = Arc::new(CancellationSource::default());
            let withdraw = lease.clone();
            let limiter = || create_rate_limiter(default_rate_limit_config()).unwrap();
            let mut adapter = PermissionAdapter {
                prompt: Some(Box::new(|prompt| {
                    assert!(
                        !prompt.signal.aborted(),
                        "withdrawn service opened a dialog"
                    );
                    ApprovalAnswer::Allow(PermissionLifetime::Once)
                })),
                ..Default::default()
            };
            if on_prompt {
                adapter.prompt_rate_limiter = Some(Box::new(limiter()));
            } else {
                adapter.rate_limiter = Some(Box::new(limiter()));
            }
            let mut policy = RuntimePermissions::new(adapter).unwrap();
            policy.set_focus_provider(Box::new(move |_| {
                withdraw.cancel();
                crate::FocusContext {
                    focused: true,
                    ms_since_focus_gain: None,
                }
            }));
            register(&mut policy);
            let manager = Mutex::new(policy);
            assert_eq!(
                approve_service(&manager, lease).unwrap_err(),
                ApprovalFailure::Cancelled
            );
            let mut policy = manager.lock().unwrap();
            assert_eq!(policy.pending_count(), 0);
            assert!(policy.grants().is_empty());
            drop(policy);
            assert!(approve_service(&manager, Arc::default()).is_ok());
        }
    }

    #[test]
    fn a_positive_gate_result_cannot_override_concurrent_service_withdrawal() {
        use std::sync::atomic::AtomicUsize;
        // The host gate runs at enqueue, queue selection, and execution.
        for withdraw_at in 1..=3 {
            let lease = Arc::new(CancellationSource::default());
            let withdraw = lease.clone();
            let visits = AtomicUsize::new(0);
            let mut policy = RuntimePermissions::new(PermissionAdapter {
                allowed: Some(Box::new(move |_, _, _| {
                    if visits.fetch_add(1, Ordering::Relaxed) + 1 == withdraw_at {
                        withdraw.cancel();
                    }
                    true
                })),
                default_decision: Some(Box::new(|_, _| crate::PermissionRuleAction::Allow)),
                ..Default::default()
            })
            .unwrap();
            register(&mut policy);
            let manager = Mutex::new(policy);
            assert_eq!(
                approve_service(&manager, lease).unwrap_err(),
                ApprovalFailure::Cancelled
            );
            assert_eq!(manager.lock().unwrap().pending_count(), 0);
        }
    }

    #[test]
    fn service_withdrawal_during_rule_evaluation_prevents_the_dialog() {
        let lease = Arc::new(CancellationSource::default());
        let withdraw = lease.clone();
        let displayed = Arc::new(AtomicBool::new(false));
        let show = displayed.clone();
        let mut policy = RuntimePermissions::new(PermissionAdapter {
            default_decision: Some(Box::new(move |_, _| {
                withdraw.cancel();
                crate::PermissionRuleAction::Ask
            })),
            prompt: Some(Box::new(move |_| {
                show.store(true, Ordering::Release);
                ApprovalAnswer::Allow(PermissionLifetime::Session)
            })),
            ..Default::default()
        })
        .unwrap();
        register(&mut policy);
        let manager = Mutex::new(policy);
        assert_eq!(
            approve_service(&manager, lease).unwrap_err(),
            ApprovalFailure::Cancelled
        );
        assert!(!displayed.load(Ordering::Acquire));
        assert!(manager.lock().unwrap().grants().is_empty());
        assert!(approve_service(&manager, Arc::default()).is_ok());
        assert!(displayed.load(Ordering::Acquire));
        assert!(manager.lock().unwrap().has_interface("reader", "theme"));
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
