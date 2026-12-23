//! Document lifetime, one-time port handoff and source-bound routing.

mod admission;
mod consent;
mod dispatch;
mod flow;
mod hooks;
mod intent;
mod launch;
mod proxy;
mod registry;

pub use admission::*;
pub use dispatch::*;
pub use flow::*;
pub use hooks::*;
pub use launch::*;
pub use proxy::*;
pub use registry::*;

use crate::{
    OriginIdentity, RuntimePlacement, ShellEnvironment, ShellRuntime, resolve_shell_environment,
};
use kehto_runtime::{ApprovalFailure, PermissionAdmission, Runtime};
use registry::{Frame, Phase};

/// The only window-level message accepted by the browser projection.
pub const NAPPLET_HELLO: &str = "napplet.hello";

/// Bridge between one trusted embedding document and a protocol runtime.
///
/// The browser parent authenticates a real `MessagePort` and keeps it private.
/// Rust holds the verified identity and binds it to a fresh session only on
/// [`accept_hello`](Self::accept_hello). No applet message may select the
/// [`FrameId`]. See [`crate::WEB_PROJECTION_JS`] for the parent module.
pub struct ShellBridge<R: ShellRuntime = Runtime> {
    runtime: R,
    options: ShellBridgeOptions,
    registry: OriginRegistry,
    destroyed: bool,
}

/// Create a bridge around an existing runtime. A new bridge has no grants.
///
/// ```
/// use kehto_runtime::Runtime;
/// use kehto_shell::create_shell_bridge;
/// let bridge = create_shell_bridge(Runtime::default());
/// assert_eq!(bridge.origin_registry().frame_ids().count(), 0);
/// ```
pub fn create_shell_bridge<R: ShellRuntime>(runtime: R) -> ShellBridge<R> {
    ShellBridge::with_options(runtime, ShellBridgeOptions::default())
}

impl<R: ShellRuntime> ShellBridge<R> {
    /// Create a bridge with host policy and lifecycle callbacks.
    pub fn with_options(runtime: R, options: ShellBridgeOptions) -> Self {
        Self {
            runtime,
            options,
            registry: OriginRegistry::default(),
            destroyed: false,
        }
    }

    /// The protocol kernel or worker connection for this bridge.
    pub fn runtime(&self) -> &R {
        &self.runtime
    }

    /// Change host grants or services. Poll [`Self::drain_deliveries`] after
    /// revocation and destroy any retired parent mounts before the next draw.
    pub fn runtime_mut(&mut self) -> &mut R {
        &mut self.runtime
    }

    /// Execution placement of this runtime.
    pub fn runtime_placement(&self) -> RuntimePlacement {
        self.runtime.runtime_placement()
    }

    /// Inspect authenticated origins and pending preparations for this bridge.
    pub fn origin_registry(&self) -> &OriginRegistry {
        &self.registry
    }

    /// Revalidate a preparation immediately before mounting its HTML. Call
    /// this after any asynchronous work between preparation and insertion.
    /// Do not mount on false. Call [`Self::close_frame`] on abandonment, or
    /// use [`Self::check_mount`] to distinguish temporary contention. Never
    /// remount an existing source even if the caller still retains its HTML.
    pub fn can_mount(&mut self, frame_id: FrameId) -> bool {
        self.check_mount(frame_id) == Ok(true)
    }

    /// As [`Self::can_mount`], but preserve a busy approval result. On
    /// [`ApprovalFailure::Busy`] keep the preparation private and retry after
    /// the outstanding prompt. Do not mount until this returns `Ok(true)`.
    pub fn check_mount(&mut self, frame_id: FrameId) -> Result<bool, ApprovalFailure> {
        if !self.check_runtime() {
            return Ok(false);
        }
        let Some(frame) = self.registry.frames.get(&frame_id) else {
            return Ok(false);
        };
        let Phase::Prepared(admission) = &frame.phase else {
            return Ok(false);
        };
        let current =
            self.grants_available(frame) && self.runtime.has_permissions() == admission.is_some();
        let current = current
            && match admission {
                Some(proof) => match self.runtime.check_admission(
                    &frame.window_id,
                    &frame.identity.principal(),
                    proof,
                ) {
                    Err(ApprovalFailure::Busy) => return Err(ApprovalFailure::Busy),
                    result => result == Ok(true),
                },
                None => true,
            };
        if !current {
            self.revoke_napplet(frame_id, NappletRevocationReason::PolicyChanged);
        }
        Ok(current && self.check_runtime())
    }

    /// Bind the first valid `napplet.hello` from the trusted parent callback.
    ///
    /// Call only after the parent has verified the iframe's exact source and
    /// one previously unclaimed port. The parent must destroy its mount when
    /// this returns false. A second handoff retires the original registration.
    pub fn accept_hello(&mut self, frame_id: FrameId) -> bool {
        if self
            .registry
            .frames
            .get(&frame_id)
            .and_then(registry::Frame::token)
            .is_some()
        {
            self.revoke_napplet(frame_id, NappletRevocationReason::SecondHello);
            return false;
        }
        if !self.can_mount(frame_id) {
            self.revoke_napplet(frame_id, NappletRevocationReason::PolicyChanged);
            return false;
        }
        let frame = &self.registry.frames[&frame_id];
        let entry = frame.session();
        let token = if let Phase::Prepared(Some(proof)) = &frame.phase {
            self.runtime.register_admitted_session(entry, proof)
        } else {
            self.runtime.register_session(entry)
        };
        let Some(token) = token else {
            self.revoke_napplet(frame_id, NappletRevocationReason::PolicyChanged);
            return false;
        };
        let frame = self
            .registry
            .frames
            .get_mut(&frame_id)
            .expect("prepared frame");
        frame.phase = Phase::Bound(token);
        self.is_live(frame_id) || self.check_binding(frame_id)
    }

    fn grants_available(&self, frame: &Frame) -> bool {
        self.environment_available(&frame.identity, &frame.environment, &frame.grants)
    }

    fn environment_available(
        &self,
        identity: &OriginIdentity,
        environment: &ShellEnvironment,
        grants: &[String],
    ) -> bool {
        if self.runtime.is_blocked(&identity.identity()) {
            return false;
        }
        let hooks = &self.options.capabilities;
        // A prepared frame has immutable grants. With no dynamic policy
        // hooks, only the registered providers can change. Avoid rebuilding
        // all domain names and service descriptors for each interval.
        if hooks.resolve_environment.is_none() && hooks.is_available.is_none() {
            if environment.services.is_empty() {
                return true;
            }
            let services = self.runtime.list_services();
            return environment
                .services
                .iter()
                .all(|service| services.contains(service));
        }
        let available = resolve_shell_environment(
            &self.options.capabilities,
            &self.runtime.list_services(),
            identity,
            grants,
        );
        environment
            .capabilities
            .domains
            .iter()
            .all(|domain| available.capabilities.supports(domain))
            && environment
                .services
                .iter()
                .all(|service| available.services.contains(service))
    }

    /// Check the exact registration and its current policy before delivering
    /// an asynchronous result. A reused window never validates an old handle.
    pub fn is_bound(&self, frame_id: FrameId) -> bool {
        self.runtime.is_available()
            && self.registry.frames.get(&frame_id).is_some_and(|frame| {
                self.grants_available(frame)
                    && frame
                        .token()
                        .is_some_and(|token| self.runtime.is_current(token))
            })
    }

    /// Determine whether the registration has expired. During contention a
    /// live frame may still be unable to send or receive. Use [`Self::is_bound`]
    /// for the final delivery check.
    pub fn is_live(&self, frame_id: FrameId) -> bool {
        self.runtime.is_available()
            && self.registry.frames.get(&frame_id).is_some_and(|frame| {
                self.grants_available(frame)
                    && frame
                        .token()
                        .is_some_and(|token| self.runtime.is_live(token))
            })
    }

    fn check_binding(&mut self, frame_id: FrameId) -> bool {
        if self.is_bound(frame_id) {
            return true;
        }
        if self.is_live(frame_id) {
            return false;
        }
        let Some(frame) = self.registry.frames.get(&frame_id) else {
            return false;
        };
        let reason = match &frame.phase {
            Phase::Prepared(_) => NappletRevocationReason::InvalidHello,
            Phase::Bound(_) => NappletRevocationReason::PolicyChanged,
        };
        self.revoke_napplet(frame_id, reason);
        false
    }

    fn check_runtime(&mut self) -> bool {
        if !self.runtime.is_available() {
            self.revoke_all(NappletRevocationReason::disconnected(
                self.runtime_placement(),
            ));
            return false;
        }
        !self.destroyed
    }

    /// Remove one mount and revoke its pending or committed authority.
    /// Calling this after a previous close is harmless.
    pub fn close_frame(&mut self, frame_id: FrameId) -> bool {
        self.revoke_napplet(frame_id, NappletRevocationReason::Host)
    }

    /// Host-initiated shutdown of the current occupant of a window slot.
    /// For an asynchronous close callback use [`Self::close_frame`] instead.
    pub fn destroy_window(&mut self, window_id: &str) -> bool {
        self.registry
            .get_frame_id(window_id)
            .is_some_and(|id| self.close_frame(id))
    }

    /// Handle a transport fault, navigation or policy change for an exact document.
    pub fn revoke_napplet(&mut self, frame_id: FrameId, reason: NappletRevocationReason) -> bool {
        let Some(frame) = self.registry.remove(frame_id) else {
            return false;
        };
        match frame.phase {
            Phase::Prepared(admission) => {
                self.cancel_admission(&frame.window_id, admission.as_ref())
            }
            Phase::Bound(token) => {
                self.runtime.destroy_bound_window(&token);
            }
        }
        self.options.revoke(NappletRevocation {
            frame_id,
            reason,
            window_id: frame.window_id,
        });
        true
    }

    fn cancel_admission(&mut self, window_id: &str, admission: Option<&PermissionAdmission>) {
        if let Some(proof) = admission {
            self.runtime.cancel_admission(window_id, proof);
        }
    }

    fn revoke_all(&mut self, reason: NappletRevocationReason) {
        for frame_id in self.registry.frame_ids().collect::<Vec<_>>() {
            self.revoke_napplet(frame_id, reason);
        }
    }

    /// Retire every prepared and bound document while keeping the runtime
    /// and its services. Call this when replacing the trusted parent page.
    /// Cancel any outstanding admission tickets separately.
    pub fn clear_frames(&mut self) {
        self.revoke_all(NappletRevocationReason::Host);
    }

    /// Permanently close this bridge. The host also closes every browser port
    /// and removes its mount via the parent's `destroy()`.
    pub fn destroy(&mut self) {
        if !self.destroyed {
            self.destroyed = true;
            self.clear_frames();
            self.runtime.destroy();
        }
    }
}

impl<R: ShellRuntime> Drop for ShellBridge<R> {
    fn drop(&mut self) {
        self.destroy();
    }
}
