use super::{FrameDelivery, FrameId};
use crate::{CapabilityHooks, NappletCompatOptions, RuntimePlacement};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Host decision before the runtime processes a private-port message.
///
/// The first valid `shell.ready` bypasses this filter. It conveys no authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NappletMessageDecision {
    /// Dispatch now unless earlier requests are still waiting.
    Dispatch,
    /// Discard the request without a reply. This host extension is outside
    /// NAP request contracts. For an established INC channel, refusing an
    /// emission, broadcast or close instead revokes the sender. The runtime
    /// then closes each channel and informs the surviving peers.
    Drop,
    /// Queue the envelope and preserve arrival order until release.
    Defer,
}

/// A fault reported by the trusted parent projection or detected by Rust.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NappletRevocationReason {
    /// Any window message other than the one private port handoff.
    WindowMessage,
    /// A frame attempted a second handoff.
    SecondHello,
    /// A malformed handoff or a port message before the handoff.
    InvalidHello,
    /// A reload or other replacement of the verified document.
    SecondLoad,
    /// The private channel closed or reported an error.
    PortClosed,
    /// More messages waited than the frame's queue allows.
    DeferredOverflow,
    /// A host filter refused traffic on an established INC channel.
    ChannelRejected,
    /// A child browsing context appeared inside the sandbox.
    NestedContext,
    /// Explicit shutdown, removal or replacement by the host.
    Host,
    /// The native callback failed.
    HostError,
    /// Host or runtime policy revoked this document.
    PolicyChanged,
    /// The runtime worker is disconnected or unhealthy.
    RuntimeWorkerFailed,
}

impl NappletRevocationReason {
    pub(super) fn disconnected(placement: RuntimePlacement) -> Self {
        match placement {
            RuntimePlacement::Main => Self::Host,
            RuntimePlacement::Worker => Self::RuntimeWorkerFailed,
        }
    }
}

/// Notification emitted after the shell drops all authority for a frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NappletRevocation {
    /// Document-specific handle. Remove this exact mount.
    pub frame_id: FrameId,
    /// Reusable host slot, for diagnostics only.
    pub window_id: String,
    /// Why the mount was removed.
    pub reason: NappletRevocationReason,
}

/// Observe an envelope with its trusted source or destination window ID.
/// Keep message content private. With panic unwinding enabled, dispatch
/// continues if the observer panics.
pub type MessageObserver = Box<dyn FnMut(&str, &Value) + Send>;
/// A decision hook receives a trusted window id followed by an untrusted message.
pub type MessageFilter = Box<dyn FnMut(&str, &Value) -> NappletMessageDecision + Send>;
/// Terminate the old mount and close its port when Rust detects a fault.
pub type RevocationHook = Box<dyn FnMut(NappletRevocation) + Send>;

/// Per-bridge hooks. They never cross the applet wire.
///
/// On a native UI thread use a channel to deliver revocations to your parent
/// document. Make that handler idempotent and index by [`FrameId`], since a
/// window may already contain another document when the event arrives.
#[derive(Default)]
pub struct ShellBridgeOptions {
    /// Limits applied before preparing executable bytes.
    pub capabilities: CapabilityHooks,
    /// Optional compatibility behavior for the injected browser namespace.
    pub compat: NappletCompatOptions,
    /// Observe typed envelopes before filtering. Keep message content private.
    pub on_napplet_message: Option<MessageObserver>,
    /// Observe each outbound envelope once when it becomes ready for the
    /// trusted transport, including `shell.init`. The first argument identifies
    /// the destination. This hook does not confirm receipt by the applet.
    pub on_send_to_napplet: Option<MessageObserver>,
    /// Defer or drop requests. A panicking filter fails closed.
    pub filter_napplet_message: Option<MessageFilter>,
    /// Invoke the parent projection's `destroy()` for this frame.
    pub on_napplet_revoked: Option<RevocationHook>,
}

fn notify(observer: &mut Option<MessageObserver>, window: &str, message: &Value) {
    if let Some(observer) = observer {
        let _ = catch_unwind(AssertUnwindSafe(|| observer(window, message)));
    }
}

impl ShellBridgeOptions {
    pub(super) fn observe(&mut self, window: &str, message: &Value) {
        notify(&mut self.on_napplet_message, window, message);
    }

    pub(super) fn handoff(&mut self, delivery: Option<FrameDelivery>) -> Option<FrameDelivery> {
        delivery.inspect(|envelope| {
            notify(
                &mut self.on_send_to_napplet,
                envelope.token.window_id(),
                &envelope.message,
            );
        })
    }

    pub(super) fn decision(&mut self, window: &str, message: &Value) -> NappletMessageDecision {
        let Some(filter) = &mut self.filter_napplet_message else {
            return NappletMessageDecision::Dispatch;
        };
        catch_unwind(AssertUnwindSafe(|| filter(window, message)))
            .unwrap_or(NappletMessageDecision::Drop)
    }

    pub(super) fn revoke(&mut self, event: NappletRevocation) {
        if let Some(handler) = &mut self.on_napplet_revoked {
            let _ = catch_unwind(AssertUnwindSafe(|| handler(event)));
        }
    }
}
