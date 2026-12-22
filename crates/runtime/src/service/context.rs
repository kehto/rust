use super::{DeliveryWaker, MessageCapabilities};
use crate::permissions::CancellationSource;
use crate::{ApprovalFailure, ApprovalSignal, SessionEntry, SessionToken};
use kehto_firewall::{PermissionCategory, PermissionPrincipal, PermissionRequirement};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

// The consumer is a single host event loop. Producers must observe a failed
// enqueue instead of growing an unbounded queue while that loop is paused.
const QUEUE_LIMIT: usize = 4096;

pub(crate) trait ServicePolicy: Send + Sync {
    fn authorize(
        &self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        lease: Arc<CancellationSource>,
    ) -> Result<ApprovalSignal, ApprovalFailure>;
    fn max_requirements(&self) -> usize;
    fn has_interface(&self, window_id: &str, domain: &str) -> bool;
}

struct Target {
    token: SessionToken,
    d_tag: String,
    manifest_key: Option<String>,
    artifact_hash: String,
    capabilities: BTreeSet<String>,
    domains: Option<BTreeSet<String>>,
    lease: Arc<CancellationSource>,
    // Services may use capabilities outside their route table. A media
    // handler can fetch a resource on the caller's behalf. Track only
    // the capability sets in use, never URLs, operation IDs or request data.
    operations: BTreeMap<BTreeSet<&'static str>, Arc<CancellationSource>>,
}

impl Target {
    fn allows(&self, domain: &str) -> bool {
        match &self.domains {
            Some(domains) => domains.contains(domain),
            None => !crate::is_extension_domain(domain),
        }
    }

    fn allows_requirement(&self, requirement: &PermissionRequirement) -> bool {
        if requirement.category == PermissionCategory::Interface {
            return self.allows(&requirement.domain);
        }
        crate::resolve_capabilities_nap(&requirement.operation)
            .sender_cap
            .is_none_or(|cap| self.capabilities.contains(cap))
    }

    fn operation_lease(
        &mut self,
        requirements: &[PermissionRequirement],
    ) -> Arc<CancellationSource> {
        let required: BTreeSet<_> = requirements
            .iter()
            .filter(|r| r.category != PermissionCategory::Interface)
            .filter_map(|r| crate::resolve_capabilities_nap(&r.operation).sender_cap)
            .collect();
        if required.is_empty() {
            return self.lease.clone();
        }
        if let Some(active) = self.operations.get(&required) {
            return active.clone();
        }
        // A service with dynamic requirements must not accumulate old sets.
        self.operations
            .retain(|_, lease| Arc::strong_count(lease) > 1 || lease.has_listeners());
        self.operations.entry(required).or_default().clone()
    }

    fn cancel_withdrawn(&mut self) {
        self.operations.retain(|required, lease| {
            let current = required.iter().all(|cap| self.capabilities.contains(*cap));
            if !current {
                lease.cancel();
            }
            current
        });
    }

    fn retire(&self) {
        self.lease.cancel();
        for lease in self.operations.values() {
            lease.cancel();
        }
    }

    fn supersedes(&self, old: &Self) -> bool {
        // Runtime::update_identity explicitly retires the services affected
        // by a revoked capability. This snapshot includes every domain, so
        // comparing it here would cancel unrelated work.
        self.token != old.token
            || match (&self.domains, &old.domains) {
                (Some(_), None) => true,
                (Some(now), Some(previous)) => !previous.is_subset(now),
                _ => false,
            }
    }
}

struct PendingDelivery {
    token: SessionToken,
    message: Value,
    signal: Option<ApprovalSignal>,
}

#[derive(Default)]
struct Attachment {
    targets: BTreeMap<String, Target>,
    pending: Vec<PendingDelivery>,
}

impl Attachment {
    fn retire(&mut self, window_id: &str) {
        if let Some(target) = self.targets.remove(window_id) {
            target.retire();
        }
        self.pending
            .retain(|delivery| delivery.token.window_id() != window_id);
    }
}

/// A service's view of live sessions. Only the runtime can attach this context.
///
/// The host owns authentication, admission and delivery. A service may inspect
/// the current caller or schedule a policy-checked push, but cannot create
/// sessions or mutate grants. Clones cease working after unregistration.
#[derive(Clone)]
pub struct ServiceRuntimeContext {
    attachment: Arc<Mutex<Attachment>>,
    waker: Option<DeliveryWaker>,
    permissions: Option<Arc<dyn ServicePolicy>>,
    push_capabilities: Arc<MessageCapabilities>,
    service_domain: Arc<str>,
}

impl ServiceRuntimeContext {
    pub(crate) fn new(
        permissions: Option<Arc<dyn ServicePolicy>>,
        push_capabilities: MessageCapabilities,
        service_domain: &str,
    ) -> Self {
        Self {
            attachment: Arc::default(),
            waker: None,
            permissions,
            push_capabilities: Arc::new(push_capabilities),
            service_domain: Arc::from(service_domain),
        }
    }

    pub(crate) fn with_waker(mut self, waker: Option<DeliveryWaker>) -> Self {
        self.waker = waker;
        self
    }

    /// Get the host's wake callback for an independent provider queue.
    /// Endpoint pushes and replies already wake the host on an empty-to-ready
    /// transition. A wake conveys no message or authority to the recipient.
    pub fn delivery_waker(&self) -> Option<DeliveryWaker> {
        self.waker.clone()
    }

    /// Ask the host to poll this service after a provider reports new work.
    /// Release any provider lock before calling this method. Without a host
    /// callback the runtime relies on the next explicit drain.
    pub fn wake(&self) {
        if let Some(wake) = &self.waker {
            // A failed host notification cannot undo an accepted delivery.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake()));
        }
    }

    // Only owned values are accessed under this lock. Host callbacks and
    // policy evaluations always happen outside it.
    fn state(&self) -> MutexGuard<'_, Attachment> {
        self.attachment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn update_window(
        &self,
        entry: &SessionEntry,
        token: &SessionToken,
        capabilities: BTreeSet<String>,
        domains: Option<BTreeSet<String>>,
    ) {
        let mut state = self.state();
        let id = token.window_id();
        let mut target = Target {
            token: token.clone(),
            d_tag: entry.d_tag.clone(),
            manifest_key: match &entry.permission_principal {
                Some(PermissionPrincipal::Verified { manifest_key, .. }) => {
                    Some(manifest_key.clone())
                }
                _ => None,
            },
            artifact_hash: entry.aggregate_hash.clone(),
            capabilities,
            domains,
            lease: Arc::default(),
            operations: BTreeMap::new(),
        };
        if let Some(old) = state.targets.get_mut(id) {
            if target.supersedes(old) {
                state.retire(id);
            } else {
                target.lease = old.lease.clone();
                target.operations = std::mem::take(&mut old.operations);
                target.cancel_withdrawn();
            }
        }
        state.targets.insert(id.to_owned(), target);
    }

    pub(crate) fn retire_window(&self, window_id: &str) {
        self.state().retire(window_id);
    }

    // Retire cross-domain operations before calling the service's host
    // callback. The callback may wake a producer on a different thread.
    pub(crate) fn withdraw_capability(&self, window_id: &str, capability: &str) {
        if let Some(target) = self.state().targets.get_mut(window_id) {
            target.capabilities.remove(capability);
            target.cancel_withdrawn();
        }
    }

    pub(crate) fn detach(&self) {
        let mut state = self.state();
        for target in state.targets.values() {
            target.retire();
        }
        *state = Attachment::default();
    }

    pub(crate) fn drain(&self) -> Vec<(SessionToken, Value)> {
        let pending = std::mem::take(&mut self.state().pending);
        pending
            .into_iter()
            .filter(|item| !item.signal.as_ref().is_some_and(ApprovalSignal::aborted))
            .map(|item| (item.token, item.message))
            .collect()
    }

    /// The authenticated applet identifier, if the window is live.
    pub fn resolve_d_tag(&self, window_id: &str) -> Option<String> {
        self.state()
            .targets
            .get(window_id)
            .map(|target| target.d_tag.clone())
    }

    /// Return the verified catalog key. Development principals have no manifest.
    pub fn resolve_manifest_key(&self, window_id: &str) -> Option<String> {
        self.state()
            .targets
            .get(window_id)
            .and_then(|target| target.manifest_key.clone())
    }

    /// Return the digest of the applet bytes before the bootstrap was added.
    pub fn resolve_artifact_hash(&self, window_id: &str) -> Option<String> {
        self.state()
            .targets
            .get(window_id)
            .map(|target| target.artifact_hash.clone())
    }

    /// Snapshot of the live windows, ordered by host ID.
    pub fn list_window_ids(&self) -> Vec<String> {
        self.state().targets.keys().cloned().collect()
    }

    /// Check the current source-bound ACL for a named capability.
    pub fn has_capability(&self, window_id: &str, capability: &str) -> bool {
        self.state()
            .targets
            .get(window_id)
            .is_some_and(|target| target.capabilities.contains(capability))
    }

    /// Capture the current recipient before starting deferred work.
    pub fn endpoint(&self, window_id: &str) -> Option<ServiceEndpoint> {
        let state = self.state();
        let target = state.targets.get(window_id)?;
        Some(self.endpoint_for(target))
    }

    fn endpoint_for(&self, target: &Target) -> ServiceEndpoint {
        ServiceEndpoint {
            context: self.clone(),
            token: target.token.clone(),
            lease: target.lease.clone(),
        }
    }

    /// Schedule a push only if the current recipient is eligible to receive it.
    /// Use [`Self::endpoint`] for work that crosses a callback or thread boundary.
    pub fn send_to_eligible_napplet(&self, window_id: &str, message: Value) -> bool {
        self.endpoint(window_id)
            .is_some_and(|recipient| recipient.push(message))
    }

    /// Returns `None` if scoped permissions were not configured by the host.
    /// A failed policy lock gives zero capacity and cannot enable a fallback.
    pub fn max_permission_requirements(&self) -> Option<usize> {
        self.permissions
            .as_ref()
            .map(|policy| policy.max_requirements())
    }

    /// Admit a single synchronous operation. For work that may be delayed,
    /// keep the signal from [`Self::authorize_with_signal`] instead.
    pub fn authorize_operation(
        &self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> Result<(), ApprovalFailure> {
        self.authorize_with_signal(window_id, operation, requirements)
            .map(drop)
    }

    /// Reserve one operation under the host's scope and temporal policies.
    ///
    /// The returned signal also tracks capabilities used on behalf of the
    /// caller, such as a resource fetch for a media service. Check it before
    /// every delayed side effect. Restoring a grant never revives older work.
    pub fn authorize_with_signal(
        &self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> Result<ApprovalSignal, ApprovalFailure> {
        let (endpoint, lease) = {
            let mut state = self.state();
            let target = state
                .targets
                .get_mut(window_id)
                .ok_or(ApprovalFailure::Cancelled)?;
            if !requirements.iter().all(|r| target.allows_requirement(r)) {
                return Err(ApprovalFailure::Denied);
            }
            (
                self.endpoint_for(target),
                target.operation_lease(requirements),
            )
        };
        let Some(permissions) = &self.permissions else {
            return Ok(ApprovalSignal::issued(lease));
        };
        let signal = permissions.authorize(window_id, operation, requirements, lease.clone())?;
        if let Err(failure) = signal
            .check()
            .and_then(|_| endpoint.check_requirements(requirements))
        {
            signal.cancel();
            return Err(failure);
        }
        let signal = signal.bound_to(lease);
        signal.check()?;
        Ok(signal)
    }

    fn allows_interface(&self, window_id: &str, domain: &str) -> bool {
        self.permissions
            .as_ref()
            .is_none_or(|policy| policy.has_interface(window_id, domain))
    }
}

/// A registration-specific reply target for deferred service operations.
///
/// When a window is retired, a grant is withdrawn or the service is replaced,
/// both delivery methods return `false`. A later session reusing the same
/// window name has a different endpoint.
#[derive(Clone)]
pub struct ServiceEndpoint {
    context: ServiceRuntimeContext,
    token: SessionToken,
    lease: Arc<CancellationSource>,
}

impl ServiceEndpoint {
    fn target<'a>(&self, state: &'a Attachment) -> Option<&'a Target> {
        state
            .targets
            .get(self.token.window_id())
            .filter(|target| Arc::ptr_eq(&target.lease, &self.lease))
    }

    // A provider can ask for more than its own domain (e.g. resource.bytes
    // for artwork). Check the original caller before and after any prompt.
    fn check_requirements(
        &self,
        requirements: &[PermissionRequirement],
    ) -> Result<(), ApprovalFailure> {
        let state = self.context.state();
        let target = self.target(&state).ok_or(ApprovalFailure::Cancelled)?;
        if requirements
            .iter()
            .all(|requirement| target.allows_requirement(requirement))
        {
            Ok(())
        } else {
            Err(ApprovalFailure::Denied)
        }
    }

    /// Check the window registration and the service's current grant lease.
    pub fn is_current(&self) -> bool {
        self.target(&self.context.state()).is_some()
    }

    /// Check that the same document is still attached to this service.
    ///
    /// A worker may use this to distinguish grant changes from a new document.
    /// This does not authorize delivery. Recheck the operation's permissions
    /// before continuing it and use a current endpoint for replies.
    pub fn is_same_registration(&self) -> bool {
        self.context
            .state()
            .targets
            .get(self.token.window_id())
            .is_some_and(|target| target.token == self.token)
    }

    /// Queue a declared host push under current interface and recipient ACL checks.
    pub fn push(&self, message: Value) -> bool {
        self.enqueue(message, true, None)
    }

    /// Queue a push tied to an operation that can end before the next drain.
    ///
    /// Closing a device session can cancel a pending read without retiring
    /// the applet window. Cancellation stops new enqueues and drops any
    /// queued events for this operation when the runtime drains the queue.
    pub fn push_with_signal(&self, message: Value, signal: &ApprovalSignal) -> bool {
        !signal.aborted() && self.enqueue(message, true, Some(signal.clone()))
    }

    /// Queue a response to an already admitted request. Only use this for
    /// request-specific responses. Unsolicited events go through [`Self::push`].
    pub fn reply(&self, message: Value) -> bool {
        self.enqueue(message, false, None)
    }

    fn enqueue(&self, message: Value, push: bool, signal: Option<ApprovalSignal>) -> bool {
        let Some(kind) = message.get("type").and_then(Value::as_str) else {
            return false;
        };
        let Some((domain, action)) = kind.split_once('.') else {
            return false;
        };
        if domain != &*self.context.service_domain
            || domain.is_empty()
            || action.is_empty()
            || !self
                .context
                .allows_interface(self.token.window_id(), domain)
        {
            return false;
        }
        let mut state = self.context.state();
        let Some(target) = self.target(&state) else {
            return false;
        };
        if !target.allows(domain) || state.pending.len() >= QUEUE_LIMIT {
            return false;
        }
        let extension = crate::is_extension_domain(domain);
        if !push && !extension && !crate::is_nap_response(kind) {
            return false;
        }
        if push
            && !crate::eligible_push(kind, &target.capabilities, &self.context.push_capabilities)
        {
            return false;
        }
        let token = target.token.clone();
        let notify = state.pending.is_empty();
        state.pending.push(PendingDelivery {
            token,
            message,
            signal,
        });
        drop(state);
        if notify {
            self.context.wake();
        }
        true
    }
}

#[cfg(test)]
mod tests;
