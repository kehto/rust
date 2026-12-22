//! Scope validation, cancellation and scoped permission admission.

use crate::permissions::CancellationSource;
use crate::{
    AclStateContainer, ApprovalFailure, ApprovalSignal, Identity, PermissionAdmission,
    PermissionAdmissionRequest, PermissionPrincipal, PermissionRequirement, Runtime,
    RuntimePermissions, ServiceHandler, SessionEntry, SessionToken, is_extension_domain,
    request_actions, resolve_capabilities_nap,
    runtime::{policy_guard, relay_service, wire_domain},
    service::ServicePolicy,
};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, TryLockError};

pub(crate) fn policy_error<T>(error: TryLockError<T>) -> ApprovalFailure {
    match error {
        TryLockError::WouldBlock => ApprovalFailure::Busy,
        TryLockError::Poisoned(_) => ApprovalFailure::Unavailable,
    }
}

enum AclChange<'a> {
    Refresh,
    Withdraw(&'a str),
    Block,
}

fn uses_capability(service: &dyn ServiceHandler, domain: &str, cap: &str) -> bool {
    if let Some(actions) = request_actions(domain) {
        return actions.iter().any(|action| {
            let caps = resolve_capabilities_nap(format!("{domain}.{action}"));
            caps.sender_cap == Some(cap) || caps.recipient_cap == Some(cap)
        });
    }
    service
        .message_capabilities()
        .into_values()
        .chain(service.push_capabilities().into_values())
        .any(|value| value.as_deref() == Some(cap))
}

impl ServicePolicy for Mutex<RuntimePermissions> {
    fn authorize(
        &self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        lease: Arc<CancellationSource>,
    ) -> Result<ApprovalSignal, ApprovalFailure> {
        RuntimePermissions::authorize_bound(self, window_id, operation, requirements, lease)
    }

    fn max_requirements(&self) -> usize {
        self.try_lock().map_or(0, |p| p.max_requirements())
    }

    fn has_interface(&self, window_id: &str, domain: &str) -> bool {
        self.try_lock()
            .is_ok_and(|p| p.has_interface(window_id, domain))
    }
}

fn artifact_hash(principal: &PermissionPrincipal) -> &str {
    match principal {
        PermissionPrincipal::Verified { artifact_hash, .. }
        | PermissionPrincipal::Development { artifact_hash, .. } => artifact_hash,
    }
}

impl Runtime {
    /// Is this exact document live and its launch authorization still current?
    /// Transient policy contention never authorizes an operation.
    pub fn is_current(&self, token: &SessionToken) -> bool {
        self.session_status(token) == Ok(true)
    }

    /// Whether this registration should survive a transport poll. Use this
    /// only to decide teardown. During temporary policy contention this returns
    /// true while [`Self::is_current`] and message delivery fail closed.
    pub fn is_live(&self, token: &SessionToken) -> bool {
        matches!(
            self.session_status(token),
            Ok(true) | Err(ApprovalFailure::Busy)
        )
    }

    pub(crate) fn session_status(&self, token: &SessionToken) -> Result<bool, ApprovalFailure> {
        if !self.sessions.is_current(token) {
            return Ok(false);
        }
        let Some(manager) = &self.permissions else {
            return Ok(true);
        };
        let policy = manager.try_lock().map_err(policy_error)?;
        Ok(self.permission_is_current(token.window_id(), &policy))
    }

    pub(crate) fn permission_is_current(&self, id: &str, policy: &RuntimePermissions) -> bool {
        policy.is_source_active(id)
            && self
                .admissions
                .get(id)
                .is_none_or(|a| policy.is_admission_current(id, a))
    }

    /// Recheck a launch without blocking the host's UI. A busy result can be
    /// retried. A stale proof can never be used for a different launch.
    pub fn check_admission(
        &self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> Result<bool, ApprovalFailure> {
        let manager = self
            .permissions
            .as_ref()
            .ok_or(ApprovalFailure::Unavailable)?;
        let policy = manager.try_lock().map_err(policy_error)?;
        Ok(policy.is_admission_for(window_id, principal, admission))
    }

    /// Return whether the host supplied scoped approval policy.
    pub fn has_permissions(&self) -> bool {
        self.permissions.is_some()
    }

    /// Apply a host-side permission management operation. Retire affected live
    /// work before the next request can use any revoked grants. Replacing or
    /// retiring a permission source also closes the original transport. Use
    /// [`Self::register_session`] to open a replacement.
    pub fn with_permissions<T>(
        &mut self,
        mutate: impl FnOnce(&mut RuntimePermissions) -> T,
    ) -> Option<T> {
        let mut policy = self.permissions.as_ref()?.lock().ok()?;
        let bound: Vec<_> = self
            .sessions
            .get_all_entries()
            .into_iter()
            .map(|entry| (&entry.window_id, policy.source_marker(&entry.window_id)))
            .collect();
        let value = mutate(&mut policy);
        let mut retired = Vec::new();
        for (window, before) in bound {
            if !before
                .zip(policy.source_marker(window))
                .is_some_and(|(a, b)| Arc::ptr_eq(&a, &b))
            {
                // Invalidate a replacement before any worker can borrow its
                // authority using the original window's endpoint.
                policy.retire(window);
                retired.push(window.clone());
            }
        }
        let invalidations = self.take_invalidations(&mut policy);
        drop(policy);
        for window in retired {
            self.destroy_window(&window);
        }
        self.invalidate_windows(invalidations);
        Some(value)
    }

    /// Check the verified ACL identity before prompting. A later ACL block
    /// invalidates the proof, even if the host unblocks the identity before bind.
    /// No source is eligible for service delivery until registration succeeds.
    pub fn prepare_admission_for(
        &mut self,
        window_id: &str,
        identity: &Identity,
        principal: PermissionPrincipal,
        request: &PermissionAdmissionRequest,
    ) -> Option<PermissionAdmission> {
        if self.destroyed || self.sessions.is_registered(window_id) || self.is_blocked(identity) {
            return None;
        }
        let manager = self.permissions.as_ref()?;
        let mut policy = manager.lock().ok()?;
        self.pending.remove(window_id);
        policy
            .register(window_id, principal.clone(), &identity.hash)
            .ok()?;
        policy.pin_preparation(window_id, identity);
        drop(policy);
        let admission = RuntimePermissions::admit_shared(manager, window_id, request);
        if admission
            .as_ref()
            .is_some_and(PermissionAdmission::is_admitted)
        {
            self.pending.insert(window_id.into(), principal);
        } else {
            policy_guard(manager).retire(window_id);
        }
        admission
    }

    /// Cancel only the preparation that issued this proof. A stale cancellation
    /// cannot remove its replacement, even for the same manifest.
    pub fn cancel_admission(&mut self, window_id: &str, admission: &PermissionAdmission) {
        if let (Some(manager), Some(principal)) = (&self.permissions, self.pending.get(window_id)) {
            let mut policy = policy_guard(manager);
            if policy.owns_admission(window_id, principal, admission) {
                policy.retire(window_id);
                self.pending.remove(window_id);
            }
        }
    }

    /// Bind an already admitted document without rotating its approval lifetime.
    /// NAP-SHELL readiness lives in the projection and confers no runtime authority.
    pub fn register_admitted_session(
        &mut self,
        entry: SessionEntry,
        admission: &PermissionAdmission,
    ) -> Option<SessionToken> {
        let id = &entry.window_id;
        let principal = entry.permission_principal.as_ref()?;
        let domains = entry.domains.as_ref()?;
        let visible = |d: &&String| d.as_str() != "shell";
        let mut policy = self.permissions.as_ref()?.lock().ok()?;
        if self.is_blocked(&entry.identity())
            || !admission.matches_identity(&entry.identity())
            || self.pending.get(id) != Some(principal)
            || artifact_hash(principal) != entry.aggregate_hash
            || domains.iter().filter(visible).collect::<BTreeSet<_>>()
                != admission.domains.iter().filter(visible).collect()
            || !policy.is_admission_for(id, principal, admission)
        {
            return None;
        }
        policy.finish_preparation(id);
        drop(policy);
        self.pending.remove(id);
        self.admissions.insert(id.clone(), admission.clone());
        Some(self.bind(entry))
    }

    pub(crate) fn can_access(&self, id: &str, domain: &str) -> bool {
        self.live_source(id, domain)
            && self
                .permissions
                .as_ref()
                .is_none_or(|manager| manager.has_interface(id, domain))
    }

    pub(crate) fn live_source(&self, id: &str, domain: &str) -> bool {
        self.sessions
            .token(id)
            .is_some_and(|token| self.is_current(&token))
            && self.exposes(id, domain)
    }

    pub(crate) fn exposes(&self, id: &str, domain: &str) -> bool {
        self.sessions
            .get_entry_by_window_id(id)
            .is_some_and(|entry| {
                entry.allows_domain(domain)
                    && (!is_extension_domain(domain) || entry.domains.is_some())
                    && !self.acl.is_blocked(&entry.identity())
            })
    }

    /// Inspect live ACL policy. Mutations go through the runtime so active
    /// subscriptions and service leases are cancelled synchronously.
    pub fn acl_state(&self) -> &AclStateContainer {
        &self.acl
    }

    /// Check a capability in the current snapshot.
    pub fn check_acl(&self, id: &Identity, capability: &str) -> bool {
        self.acl.check(id, capability)
    }

    /// Return the explicit suspension flag for this identity.
    pub fn is_blocked(&self, id: &Identity) -> bool {
        self.acl.is_blocked(id)
    }

    /// Grant one capability. Unknown capability names return false.
    pub fn grant(&mut self, id: &Identity, capability: &str) -> bool {
        if !self.acl.grant(id, capability) {
            return false;
        }
        self.update_identity(id, AclChange::Refresh);
        true
    }

    /// Revoke one grant for every active window of the principal.
    pub fn revoke(&mut self, id: &Identity, capability: &str) -> bool {
        if !self.acl.revoke(id, capability) {
            return false;
        }
        self.update_identity(id, AclChange::Withdraw(capability));
        true
    }

    /// Block every live window and retire pending operations and channels.
    pub fn block(&mut self, id: &Identity) {
        self.acl.block(id);
        if let Some(manager) = &self.permissions {
            for window in policy_guard(manager).cancel_preparations_for(id) {
                self.pending.remove(&window);
            }
        }
        self.update_identity(id, AclChange::Block);
    }

    /// Allow previously held grants without reviving old subscriptions or leases.
    pub fn unblock(&mut self, id: &Identity) {
        self.acl.unblock(id);
        self.update_identity(id, AclChange::Refresh);
    }

    /// Update the live aggregate quota without deleting existing data.
    pub fn set_state_quota(&mut self, id: &Identity, bytes: u64) -> Result<(), &'static str> {
        self.acl.set_state_quota(id, bytes)
    }

    /// Persist the live ACL. A failure leaves current authorization intact.
    pub fn persist_acl(&mut self) -> bool {
        self.acl.persist()
    }

    fn update_identity(&mut self, id: &Identity, change: AclChange<'_>) {
        let windows: Vec<_> = self
            .sessions
            .get_all_entries()
            .into_iter()
            .filter(|entry| entry.identity() == *id)
            .map(|entry| entry.window_id.clone())
            .collect();
        for window in windows {
            if !matches!(change, AclChange::Refresh) {
                let cap = match change {
                    AclChange::Withdraw(cap) => Some(cap),
                    _ => None,
                };
                if cap.is_none() {
                    self.sessions.forget_update(&window);
                }
                if let Some(gate) = &mut self.legacy {
                    gate.retire(&window);
                }
                self.leases.revoke(&window, cap);
                if let Some(manager) = &self.permissions {
                    if cap.is_some() {
                        policy_guard(manager).cancel_pending_for(&window);
                    } else {
                        policy_guard(manager).cancel_window(&window);
                    }
                }
                for (domain, service) in &mut self.services {
                    let Some(context) = self.contexts.get(domain) else {
                        continue;
                    };
                    if cap.is_none_or(|value| {
                        uses_capability(service.as_ref(), wire_domain(domain), value)
                    }) {
                        if is_extension_domain(domain) {
                            self.leases.detach(domain, Some(&window));
                        }
                        context.retire_window(&window);
                    } else if let Some(cap) = cap {
                        context.withdraw_capability(&window, cap);
                    }
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        service.on_capability_revoked(&window, cap);
                    }));
                }
                self.revoke_routes(&window, cap);
            }
            self.refresh_window(&window);
        }
    }

    fn revoke_routes(&mut self, window: &str, cap: Option<&str>) {
        let mut responses = Vec::new();
        if matches!(cap, None | Some("relay:read")) {
            self.counts.retire(window);
            responses = self
                .relay
                .revoke_relay_subscriptions(window, relay_service(&mut self.services));
            let terminal = self.inc.revoke_window(window);
            self.queue(terminal);
        }
        if matches!(cap, None | Some("relay:write")) {
            responses.extend(self.relay.revoke_relay_publishes(window));
        }
        self.queue(
            responses
                .into_iter()
                .map(|message| (window.into(), message))
                .collect(),
        );
    }

    pub(crate) fn apply_invalidations(&mut self) -> Result<(), ApprovalFailure> {
        let Some(manager) = &self.permissions else {
            return Ok(());
        };
        let mut policy = manager.try_lock().map_err(policy_error)?;
        let affected = self.take_invalidations(&mut policy);
        drop(policy);
        self.invalidate_windows(affected);
        Ok(())
    }

    fn take_invalidations(&self, policy: &mut RuntimePermissions) -> Vec<(String, bool)> {
        // Decide which endpoints survive in the same snapshot that removes
        // the invalidations. A service's teardown hook may start another
        // operation and temporarily occupy the policy lock.
        policy
            .take_invalidations()
            .into_iter()
            .map(|window| {
                let refresh = self.sessions.is_registered(&window)
                    && self.permission_is_current(&window, policy);
                (window, refresh)
            })
            .collect()
    }

    fn invalidate_windows(&mut self, affected: Vec<(String, bool)>) {
        for (window, refresh) in affected {
            self.leases.revoke(&window, None);
            for context in self.contexts.values() {
                context.retire_window(&window);
            }
            for service in self.services.values_mut() {
                let _ = catch_unwind(AssertUnwindSafe(|| service.on_permission_revoked(&window)));
            }
            self.revoke_routes(&window, None);
            if refresh {
                self.refresh_window(&window);
            }
        }
    }
}

#[cfg(test)]
mod tests;
