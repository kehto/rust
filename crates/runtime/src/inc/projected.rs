//! Lend an immutable, projection-owned value to a single routing operation.

use super::{Dispatch, IncRuntime, has_inc};
use crate::{
    SessionRegistry, SessionToken, format_denial_reason, is_nap_request, resolve_capabilities_nap,
    results::denial,
};
use serde_json::Value;

/// A control envelope and its optional payload, separated by the trusted
/// adapter after authenticating the port. The adapter owns the snapshot and
/// measures it under the projection's value model. Neither the size nor the
/// limit may come from fields in an applet message.
///
/// The payload has no serialized handle. The router borrows it only for
/// synchronous delivery to the intended recipients.
pub struct ProjectedIncMessage<'a, T: ?Sized> {
    /// Original INC request without the `payload` property.
    pub envelope: &'a Value,
    /// Absent and explicitly null payloads are distinct.
    pub payload: Option<&'a T>,
    /// Size of the snapshot, including backing stores reachable through views.
    pub payload_bytes: usize,
    /// Host ceiling used by the sending binding and all receiving adapters.
    pub max_payload_bytes: usize,
}

impl<T: ?Sized> ProjectedIncMessage<'_, T> {
    fn accepts(&self, kind: &str) -> bool {
        if self.envelope.get("payload").is_some()
            || !kind.starts_with("inc.")
            || !is_nap_request(kind)
        {
            return false;
        }
        match self.payload {
            Some(_) => matches!(
                kind,
                "inc.emit" | "inc.channel.emit" | "inc.channel.broadcast"
            ),
            None => self.payload_bytes == 0,
        }
    }
}

/// A synchronous handoff to a specific registration. Attach the borrowed
/// payload only when supplied. Return false on an unavailable recipient,
/// incompatible value model or failed write. A channel handoff failure
/// closes that channel and leaves other broadcast destinations intact.
pub type ProjectedIncDelivery<'a, T> = dyn FnMut(&SessionToken, Value, Option<&T>) -> bool + 'a;

impl IncRuntime {
    /// Route an INC request from the original authenticated registration.
    ///
    /// The standalone host supplies its capability check for both the sender
    /// and eligible peers. Established channels use their open-time decision.
    /// Call [`Self::revoke_window`] when that decision expires and
    /// [`Self::retire_endpoint`] before replacing a registration.
    ///
    /// The binding must reject excluded values and oversized topic emits
    /// before posting them. Oversized channel messages reach this method so
    /// the router can close each affected channel with a terminal reason.
    pub fn handle_projected_message<T: ?Sized>(
        &mut self,
        token: &SessionToken,
        message: ProjectedIncMessage<'_, T>,
        sessions: &SessionRegistry,
        eligible: &dyn Fn(&str, &str) -> bool,
        deliver: &mut ProjectedIncDelivery<'_, T>,
    ) {
        let window = token.window_id();
        let kind = message.envelope["type"].as_str().unwrap_or_default();
        if !sessions.is_current(token) || !has_inc(sessions, window) || !message.accepts(kind) {
            return;
        }
        let mut request = Dispatch {
            window,
            token: token.clone(),
            message: message.envelope,
            sessions,
            projected_fits: Some(message.payload_bytes <= message.max_payload_bytes),
            deliver: &mut |id, envelope, event| {
                let payload = if event { message.payload } else { None };
                sessions
                    .token(id)
                    .is_some_and(|target| deliver(&target, envelope, payload))
            },
        };
        if let Some(cap) = resolve_capabilities_nap(kind).sender_cap
            && !eligible(window, cap)
        {
            if let Some(reply) = denial(message.envelope, &format_denial_reason(cap)) {
                request.reply(reply);
            }
            return;
        }
        self.route(request, eligible);
    }
}
