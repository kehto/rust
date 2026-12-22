//! Handoff of accepted NAP-INTENT work to its verified destination.

use super::{FrameDelivery, FrameId, ShellBridge};
use crate::{ShellRuntime, normalize_intent_uri};
use serde::Serialize;
use serde_json::json;

impl<R: ShellRuntime> ShellBridge<R> {
    /// Prepare one accepted delivery for the selected target's private port.
    ///
    /// Pass the trusted resolver's `handler` and `delivery` fields. Only the
    /// resolver can attest the original sender. Never pass an applet-supplied
    /// envelope, raw invocation or the host's internal dispatch record here.
    /// The sender may already have closed by the time the target is ready.
    ///
    /// The target must still advertise this exact convention in its verified
    /// manifest, expose `intent` and hold `intent:read`. Readiness is the
    /// bound private port, independent of optional shell messages.
    ///
    /// Keep ownership of the work until the mount actually accepts the
    /// message. A `None` result never queues or consumes the work. If the
    /// handoff is delayed, recheck [`Self::can_deliver`] before sending.
    pub fn deliver_intent(
        &mut self,
        frame_id: FrameId,
        handler: &str,
        delivery: &impl Serialize,
    ) -> Option<FrameDelivery> {
        let frame = self.registry.frames.get(&frame_id)?;
        if frame.identity.manifest_key != handler
            || !frame.environment.capabilities.supports("intent")
            || !frame.outgoing.is_empty()
        {
            return None;
        }
        let delivery = serde_json::to_value(delivery).ok()?;
        let convention = delivery["convention"].as_str()?;
        let request = normalize_intent_uri(convention, None).ok()?;
        if !frame.intent_contracts.contains(convention)
            || request.convention != convention
            || delivery["archetype"] != request.archetype
            || delivery["action"] != request.action
            || delivery["sender"].as_str().is_none_or(str::is_empty)
            || !delivery.as_object()?.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "sender" | "archetype" | "action" | "convention" | "payload"
                )
            })
        {
            return None;
        }
        let envelope = json!({"type": "intent.deliver", "delivery": delivery});
        let reply = self.eligible_push(frame_id, &envelope)?;
        let handoff = FrameDelivery::from_runtime(frame_id, reply)?;
        self.options
            .handoff(self.can_deliver(&handoff).then_some(handoff))
    }
}
