//! Scoped approvals for authenticated windows.
//!
//! Register the identity verified by the shell, admit the document's declared
//! interfaces, then authorize the exact requirements for each protected operation.
//! The runtime checks the ACL and the exposed domain independently. An optional
//! [`PermissionAdapter::allowed`] gate can add another live check.
//!
//! `RuntimePermissions` owns its state. Synchronous hosts can call [`RuntimePermissions::run`].
//! Event loops can instead [start an approval](RuntimePermissions::begin_approval),
//! [poll](RuntimePermissions::poll_approval) and [answer](RuntimePermissions::answer_approval)
//! without holding a lock across UI work.
//!
//! ```
//! use kehto_firewall::{PermissionLifetime, PermissionPrincipal, PermissionRequirement};
//! use kehto_runtime::permissions::*;
//!
//! let mut permissions = RuntimePermissions::new(PermissionAdapter {
//!     prompt: Some(Box::new(|_| ApprovalAnswer::Allow(PermissionLifetime::Once))),
//!     ..Default::default()
//! })?;
//! let hash = "a".repeat(64);
//! let principal = PermissionPrincipal::Development {
//!     target: "http://localhost:5173".into(),
//!     artifact_hash: hash.clone(),
//! };
//! permissions.register("preview", principal, &hash)?;
//! let signal = permissions.authorize("preview", "theme.get",
//!     &[PermissionRequirement::interface("theme")])?;
//! assert!(!signal.aborted());
//! assert!(permissions.grants().is_empty());
//! permissions.retire("preview");
//! assert!(signal.aborted());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod admission;
mod approval;
mod config;
mod coordinator;
mod deferred;
mod launch;
mod listener;
mod persistence;
mod policy;
mod shared;
mod temporal;

pub use admission::*;
pub use approval::*;
pub use config::*;
pub use coordinator::{ApprovalProgress, ApprovalTicket};
pub use deferred::{AdmissionProgress, AdmissionTicket};
pub use launch::DocumentAdmissionTicket;
pub use listener::ApprovalListener;
pub(crate) use listener::CancellationSource;
pub use persistence::{PermissionPersistence, PermissionStorageFailure};
pub(crate) use shared::OperationBinding;
pub use temporal::*;

use coordinator::Pending;
use kehto_firewall::{
    PermissionPrincipal, PermissionRequirement, PermissionState, create_permission_state,
    permission_limits, permission_principal_key,
};
use persistence::Health;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// Losing a diagnostic or cleanup hook must not alter an access decision.
fn observe(callback: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(callback));
}

fn next_id() -> u64 {
    static SEQUENCE: AtomicU64 = AtomicU64::new(1);
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

struct Source {
    principal: PermissionPrincipal,
    subject: String,
    session_id: String,
    started: u64,
    focused: bool,
    generation: Arc<CancellationSource>,
    lifetime: Arc<AtomicBool>,
    revision: Arc<()>,
}

impl Source {
    fn cancel(&mut self) {
        self.generation.cancel();
        self.generation = Arc::default();
    }
}

/// Approval manager for one runtime. Registration and all host policy changes pass here.
///
/// A request handle is scoped to the issuing instance. Request IDs are host-generated
/// bookkeeping tokens, independent of any ID supplied on the applet wire.
pub struct RuntimePermissions {
    adapter: PermissionAdapter,
    focus: Option<crate::FocusContextProvider>,
    prompt: Option<Arc<Mutex<PromptHandler>>>,
    state: PermissionState,
    health: Health,
    max_requirements: usize,
    sources: BTreeMap<String, Source>,
    preparations: BTreeMap<String, launch::Preparation>,
    pending: Vec<Pending>,
    invalidated: BTreeSet<String>,
    listeners: BTreeMap<u64, Box<dyn FnMut() + Send>>,
    disposed: bool,
}

impl RuntimePermissions {
    /// Validate policy and queue bounds, then load the durable snapshot once.
    ///
    /// An unreadable policy produces a closed manager, so a host can explicitly
    /// inspect [`Self::available`] and recover with [`Self::clear`].
    pub fn new(mut adapter: PermissionAdapter) -> Result<Self, PermissionConfigError> {
        if adapter.max_pending == 0
            || (adapter.max_pending as u64) >= (1 << 53)
            || !(1..=2_147_483_647).contains(&adapter.timeout_ms)
        {
            return Err(PermissionConfigError::QueueLimits);
        }
        let limits = permission_limits(&adapter.policy).map_err(PermissionConfigError::Policy)?;
        let mut permissions = Self {
            focus: None,
            prompt: adapter
                .prompt
                .take()
                .map(|callback| Arc::new(Mutex::new(callback))),
            adapter,
            state: create_permission_state(),
            health: Health::Ready,
            max_requirements: limits.max_requirements,
            sources: BTreeMap::new(),
            preparations: BTreeMap::new(),
            pending: Vec::new(),
            invalidated: BTreeSet::new(),
            listeners: BTreeMap::new(),
            disposed: false,
        };
        permissions.load();
        Ok(permissions)
    }

    /// Maximum requirement count, including implicit domain access added before a prompt.
    pub fn max_requirements(&self) -> usize {
        self.max_requirements
    }

    /// Bind one host-verified identity to a fresh endpoint lifetime.
    ///
    /// The shell verifies the signed manifest and bytes first. Registration checks
    /// that the supplied principal agrees with the artifact digest. A failed
    /// replacement never leaves the previous endpoint authorized.
    pub fn register(
        &mut self,
        window_id: &str,
        principal: PermissionPrincipal,
        aggregate_hash: &str,
    ) -> ApprovalOutcome<()> {
        self.retire(window_id);
        if self.disposed {
            return Err(ApprovalFailure::Cancelled);
        }
        let hash = match &principal {
            PermissionPrincipal::Verified { artifact_hash, .. }
            | PermissionPrincipal::Development { artifact_hash, .. } => artifact_hash,
        };
        if hash != aggregate_hash {
            return Err(ApprovalFailure::Denied);
        }
        let subject = permission_principal_key(&principal).map_err(|_| ApprovalFailure::Denied)?;
        self.sources.insert(
            window_id.into(),
            Source {
                principal,
                subject,
                session_id: format!("session-{}", next_id()),
                started: (self.adapter.now)(),
                focused: true,
                generation: Arc::default(),
                lifetime: Arc::default(),
                revision: Arc::default(),
            },
        );
        Ok(())
    }

    fn source(&self, window_id: &str) -> ApprovalOutcome<&Source> {
        if self.disposed {
            return Err(ApprovalFailure::Cancelled);
        }
        self.sources
            .get(window_id)
            .filter(|_| self.available())
            .ok_or(ApprovalFailure::Unavailable)
    }

    /// Keep a direct session bound to the exact source initially registered.
    /// Unlike the approval generation, this changes only on source replacement.
    pub(crate) fn source_marker(&self, window_id: &str) -> Option<Arc<AtomicBool>> {
        self.sources
            .get(window_id)
            .map(|source| source.lifetime.clone())
    }

    /// Whether this window still has a registered permission endpoint.
    pub fn is_source_active(&self, window_id: &str) -> bool {
        self.sources.contains_key(window_id)
    }

    /// Active identities, including windows covered solely by host rules.
    pub fn principals(&self) -> Vec<&PermissionPrincipal> {
        self.sources
            .values()
            .map(|source| &source.principal)
            .collect()
    }

    pub(crate) fn set_focus_provider(&mut self, provider: crate::FocusContextProvider) {
        self.focus = Some(provider);
    }

    /// Update host-attested focus when no live provider is installed.
    /// A runtime's configured focus provider takes precedence on each charge.
    pub fn set_focused(&mut self, window_id: &str, focused: bool) {
        if let Some(source) = self.sources.get_mut(window_id) {
            source.focused = focused;
        }
    }

    fn allowed(
        &self,
        window_id: &str,
        requirements: &[PermissionRequirement],
        phase: PermissionPhase,
    ) -> bool {
        self.adapter.allowed.as_ref().is_none_or(|check| {
            catch_unwind(AssertUnwindSafe(|| check(window_id, requirements, phase)))
                .unwrap_or(false)
        })
    }

    /// Dismiss this window's prompts and queued decisions after an ACL change.
    /// Already approved operations keep their individual service leases.
    pub fn cancel_pending_for(&mut self, window_id: &str) {
        self.pending.retain(|entry| {
            if entry.window_id == window_id {
                entry.signal.cancel();
                return false;
            }
            true
        });
    }

    /// Cancel approval and execution signals for one source. Grants remain installed.
    pub fn cancel_window(&mut self, window_id: &str) {
        if let Some(source) = self.sources.get_mut(window_id) {
            source.cancel();
            self.pending.retain(|entry| entry.window_id != window_id);
        }
    }

    /// Cancel every outstanding operation, leaving all registrations in place.
    pub fn cancel_pending(&mut self) {
        self.pending.clear();
        for source in self.sources.values_mut() {
            source.cancel();
        }
    }

    /// Retire one registration and its temporary grants. Other windows remain live.
    pub fn retire(&mut self, window_id: &str) {
        if let Some(mut source) = self.sources.remove(window_id) {
            source.lifetime.store(true, Ordering::Release);
            self.invalidated.remove(window_id);
            self.finish_preparation(window_id);
            source.cancel();
            self.pending.retain(|entry| entry.window_id != window_id);
            self.state = self
                .state
                .retain(|grant| grant.session_id.as_ref() != Some(&source.session_id));
            for policy in [
                &mut self.adapter.rate_limiter,
                &mut self.adapter.prompt_rate_limiter,
            ]
            .into_iter()
            .flatten()
            {
                observe(|| policy.retire(&source.subject, &source.session_id));
            }
            self.notify();
        }
    }

    fn invalidate(&mut self, affected: impl Fn(&Source) -> bool) {
        for (window, source) in &mut self.sources {
            if affected(source) {
                source.revision = Arc::default();
                source.cancel();
                self.invalidated.insert(window.clone());
            }
        }
        self.pending.retain(|entry| !entry.signal.aborted());
        self.notify();
    }

    /// Close live work after a rules change. Existing admissions can still be
    /// revalidated against the new rules using [`Self::is_admission_current`].
    pub fn rules_changed(&mut self) {
        if !self.disposed {
            self.cancel_pending();
            self.invalidated.extend(self.sources.keys().cloned());
            self.notify();
        }
    }

    /// Drain the source IDs that need service, subscription and channel cleanup.
    pub fn take_invalidations(&mut self) -> Vec<String> {
        std::mem::take(&mut self.invalidated).into_iter().collect()
    }

    /// Register a notification for grant invalidation. The returned token can
    /// be passed to [`Self::unsubscribe_invalidation`].
    pub fn subscribe_invalidation(&mut self, listener: impl FnMut() + Send + 'static) -> u64 {
        let id = next_id();
        self.listeners.insert(id, Box::new(listener));
        id
    }

    /// Stop notifications. Returns false if the listener was already removed.
    pub fn unsubscribe_invalidation(&mut self, id: u64) -> bool {
        self.listeners.remove(&id).is_some()
    }

    fn notify(&mut self) {
        for listener in self.listeners.values_mut() {
            observe(listener);
        }
    }

    /// Cancel every endpoint and permanently stop accepting requests.
    pub fn destroy(&mut self) {
        self.disposed = true;
        self.listeners.clear();
        while let Some(window) = self.sources.keys().next().cloned() {
            self.retire(&window);
        }
    }
}

impl Drop for RuntimePermissions {
    fn drop(&mut self) {
        self.destroy();
    }
}
