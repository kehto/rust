//! Narrow entry points for hosts that connect one domain at a time.

use super::{FrameDelivery, FrameId, ShellBridge};
use crate::ShellRuntime;
use kehto_runtime::Runtime;
use serde_json::Value;

/// A domain-specific view over the same source, policy and transport checks as
/// the bridge. Only proxies for host-directed device events expose `emit`.
pub struct DomainProxy<'a, R: ShellRuntime, const EMIT: bool> {
    bridge: &'a mut ShellBridge<R>,
    domain: &'static str,
}

impl<R: ShellRuntime, const EMIT: bool> DomainProxy<'_, R, EMIT> {
    fn accepts(&self, envelope: &Value) -> bool {
        envelope
            .get("type")
            .and_then(Value::as_str)
            .and_then(|kind| kind.split_once('.'))
            .is_some_and(|(domain, _)| domain == self.domain)
    }

    /// Submit an applet request on its original transport. Envelopes from
    /// another domain are ignored before they can reach any host hook.
    pub fn dispatch(&mut self, frame_id: FrameId, envelope: &Value) -> Vec<FrameDelivery> {
        if !self.accepts(envelope) {
            return Vec::new();
        }
        self.bridge.handle_message(frame_id, envelope)
    }
}

impl<R: ShellRuntime> DomainProxy<'_, R, true> {
    /// Deliver an authorized host event to one exact registration. The host
    /// must check ownership of the action, notification or media session.
    /// This path cannot send a correlated result or change the granted domains.
    pub fn emit(&mut self, frame_id: FrameId, envelope: &Value) -> Option<FrameDelivery> {
        if !self.accepts(envelope)
            || !matches!(
                envelope["type"].as_str()?,
                "keys.action"
                    | "keys.bindings"
                    | "media.session.ended"
                    | "media.state"
                    | "media.capabilities"
                    | "media.command"
                    | "media.controls"
                    | "notify.action"
                    | "notify.clicked"
                    | "notify.dismissed"
                    | "notify.controls"
            )
        {
            return None;
        }
        let delivery = self.bridge.eligible_push(frame_id, envelope)?;
        self.bridge.route_reply(delivery)
    }
}

/// Read-only identity request proxy. Use [`ShellBridge::publish_identity_changed`]
/// for sign-in and sign-out.
pub type IdentityProxy<'a, R = Runtime> = DomainProxy<'a, R, false>;
/// Read-only theme request proxy. Use [`ShellBridge::publish_theme`] for changes.
pub type ThemeProxy<'a, R = Runtime> = DomainProxy<'a, R, false>;
/// Request and event proxy for keyboard bindings.
pub type KeysProxy<'a, R = Runtime> = DomainProxy<'a, R, true>;
/// Request and event proxy for media sessions.
pub type MediaProxy<'a, R = Runtime> = DomainProxy<'a, R, true>;
/// Request and event proxy for notification interactions.
pub type NotifyProxy<'a, R = Runtime> = DomainProxy<'a, R, true>;

/// Connect an identity handler. Direct identity delivery is unavailable.
///
/// ```compile_fail
/// use kehto_shell::{FrameId, ShellBridge, create_identity_proxy};
/// fn send(bridge: &mut ShellBridge, id: FrameId) {
///     create_identity_proxy(bridge).emit(id, &serde_json::json!({"type":"identity.changed","pubkey":""}));
/// }
/// ```
pub fn create_identity_proxy<R: ShellRuntime>(bridge: &mut ShellBridge<R>) -> IdentityProxy<'_, R> {
    DomainProxy {
        bridge,
        domain: "identity",
    }
}

/// Connect a theme handler. Changes use the bridge's live recipient checks.
///
/// ```compile_fail
/// use kehto_shell::{FrameId, ShellBridge, create_theme_proxy};
/// fn send(bridge: &mut ShellBridge, id: FrameId) {
///     create_theme_proxy(bridge).emit(id, &serde_json::json!({"type":"theme.changed"}));
/// }
/// ```
pub fn create_theme_proxy<R: ShellRuntime>(bridge: &mut ShellBridge<R>) -> ThemeProxy<'_, R> {
    DomainProxy {
        bridge,
        domain: "theme",
    }
}

/// Connect a keyboard handler.
pub fn create_keys_proxy<R: ShellRuntime>(bridge: &mut ShellBridge<R>) -> KeysProxy<'_, R> {
    DomainProxy {
        bridge,
        domain: "keys",
    }
}

/// Connect a media handler.
pub fn create_media_proxy<R: ShellRuntime>(bridge: &mut ShellBridge<R>) -> MediaProxy<'_, R> {
    DomainProxy {
        bridge,
        domain: "media",
    }
}

/// Connect a notification handler.
pub fn create_notify_proxy<R: ShellRuntime>(bridge: &mut ShellBridge<R>) -> NotifyProxy<'_, R> {
    DomainProxy {
        bridge,
        domain: "notify",
    }
}
