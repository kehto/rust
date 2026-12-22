use super::{
    FrameDelivery, FrameId, NappletMessageDecision, NappletRevocationReason, ShellBridge,
    registry::Frame,
};
use crate::ShellRuntime;
use kehto_runtime::{Delivery, is_nap_request, is_nap_response};
use serde_json::{Value, json};

/// Maximum requests that can wait behind a host decision for one document.
pub const MAX_DEFERRED_MESSAGES: usize = 1024;

enum WaitingFor {
    Policy,
    Host,
}

/// Outcome of releasing a document's queue in arrival order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeferredRelease {
    /// Number of requests submitted to the runtime, including any it denied.
    pub released: usize,
    /// Replies and events for the appropriate bound ports.
    pub deliveries: Vec<FrameDelivery>,
}

fn shell_ready(frame_id: FrameId, frame: &mut Frame) -> Vec<FrameDelivery> {
    if frame.init_sent || !frame.environment.capabilities.supports("shell") {
        return Vec::new();
    }
    frame.init_sent = true;
    vec![FrameDelivery {
        frame_id,
        message: json!({
            "type": "shell.init",
            "capabilities": frame.environment.capabilities,
            "services": frame.environment.services,
        }),
    }]
}

impl<R: ShellRuntime> ShellBridge<R> {
    /// Receive an envelope from the private port for this exact frame.
    ///
    /// The caller must take `frame_id` from the trusted mount, never from
    /// `message`. The first optional `shell.ready` receives the original
    /// environment snapshot. Extra fields cannot change identity or grants.
    /// Returned messages can target *other* frames, for example on an INC send.
    /// A live, temporarily busy approval manager delays requests until the
    /// next [`Self::drain_deliveries`] or inbound message.
    pub fn handle_message(&mut self, frame_id: FrameId, message: &Value) -> Vec<FrameDelivery> {
        if !self.check_runtime() {
            return Vec::new();
        }
        let current = self.check_binding(frame_id);
        let Some(frame) = self.registry.frames.get_mut(&frame_id) else {
            return Vec::new();
        };
        if current && frame.waiting.is_empty() {
            return self.dispatch(frame_id, message);
        }
        // The policy lock can be temporarily held by an unrelated host
        // prompt. Keep the port live without dispatching under stale grants.
        self.enqueue(frame_id, message, WaitingFor::Policy);
        self.resume_waiting(frame_id)
    }

    fn enqueue(&mut self, frame_id: FrameId, message: &Value, gate: WaitingFor) {
        let frame = self
            .registry
            .frames
            .get_mut(&frame_id)
            .expect("bound frame");
        if frame.waiting.len() + frame.deferred.len() >= MAX_DEFERRED_MESSAGES {
            self.revoke_napplet(frame_id, NappletRevocationReason::DeferredOverflow);
            return;
        }
        let queue = match gate {
            WaitingFor::Policy => &mut frame.waiting,
            WaitingFor::Host => &mut frame.deferred,
        };
        queue.push_back(message.clone());
    }

    fn resume_waiting(&mut self, frame_id: FrameId) -> Vec<FrameDelivery> {
        let mut replies = Vec::new();
        while self
            .registry
            .frames
            .get(&frame_id)
            .is_some_and(|frame| !frame.waiting.is_empty())
            && self.check_binding(frame_id)
        {
            let frame = self
                .registry
                .frames
                .get_mut(&frame_id)
                .expect("bound frame");
            let message = frame.waiting.pop_front().expect("waiting message");
            replies.extend(self.dispatch(frame_id, &message));
        }
        replies
    }

    fn dispatch(&mut self, frame_id: FrameId, message: &Value) -> Vec<FrameDelivery> {
        let Some(kind) = message.get("type").and_then(Value::as_str) else {
            return Vec::new();
        };
        let frame = self
            .registry
            .frames
            .get_mut(&frame_id)
            .expect("bound frame");
        self.options.observe(&frame.window_id, message);
        if kind == "shell.ready" {
            return shell_ready(frame_id, frame);
        }
        if !is_nap_request(kind) || !frame.exposes(kind) {
            return Vec::new();
        }
        let decision = self.options.decision(&frame.window_id, message);
        if decision == NappletMessageDecision::Drop {
            // NAP-INC 005a70f, Channel management. An established channel
            // cannot silently lose traffic even when a host filter fails.
            if matches!(
                kind,
                "inc.channel.emit" | "inc.channel.broadcast" | "inc.channel.close"
            ) {
                self.revoke_napplet(frame_id, NappletRevocationReason::ChannelRejected);
                let replies = self.runtime.drain_deliveries();
                return self.route(replies);
            }
            return Vec::new();
        }
        if decision == NappletMessageDecision::Defer || !frame.deferred.is_empty() {
            self.enqueue(frame_id, message, WaitingFor::Host);
            return Vec::new();
        }
        let replies = self
            .runtime
            .handle_bound_message(frame.token().expect("bound token"), message);
        self.route(replies)
    }

    /// Recheck current policy as each queued request reaches the runtime.
    /// A replacement frame cannot release or receive the old document's queue.
    pub fn release_deferred(&mut self, frame_id: FrameId) -> DeferredRelease {
        let mut result = DeferredRelease::default();
        while self.check_runtime() && self.is_bound(frame_id) {
            let frame = self
                .registry
                .frames
                .get_mut(&frame_id)
                .expect("bound frame");
            let Some(message) = frame.deferred.pop_front() else {
                break;
            };
            let replies = self
                .runtime
                .handle_bound_message(frame.token().expect("bound token"), &message);
            result.released += 1;
            result.deliveries.extend(self.route(replies));
        }
        result
    }

    /// Recheck prepared and active documents after a host policy change.
    ///
    /// The runtime reads native adapters directly. For ordered worker-side
    /// mutations use [`crate::RuntimeWorker::sync_host_state`] first. This
    /// check does not consume any replies. Call [`Self::drain_deliveries`]
    /// to forward asynchronous results and any peer closure notifications.
    /// Returns false if the runtime is unavailable.
    pub fn sync_host_state(&mut self) -> bool {
        if !self.check_runtime() {
            return false;
        }
        for id in self.registry.frame_ids().collect::<Vec<_>>() {
            if self
                .registry
                .frames
                .get(&id)
                .and_then(Frame::token)
                .is_some()
            {
                self.check_binding(id);
            } else {
                self.can_mount(id);
            }
        }
        self.check_runtime()
    }

    /// Collect late replies and revoke obsolete bindings. Call this after
    /// host policy changes, a close, or a worker/service wake-up.
    pub fn drain_deliveries(&mut self) -> Vec<FrameDelivery> {
        if !self.sync_host_state() {
            return Vec::new();
        }
        let replies = self.runtime.drain_deliveries();
        let mut deliveries = self.route(replies);
        for id in self.registry.frame_ids().collect::<Vec<_>>() {
            deliveries.extend(self.resume_waiting(id));
        }
        deliveries
    }

    fn route(&mut self, replies: Vec<Delivery>) -> Vec<FrameDelivery> {
        if !self.check_runtime() {
            return Vec::new();
        }
        replies
            .into_iter()
            .filter_map(|reply| self.route_reply(reply))
            .collect()
    }

    pub(super) fn route_reply(&mut self, reply: Delivery) -> Option<FrameDelivery> {
        let frame_id = self.registry.get_frame_id(&reply.window_id)?;
        let frame = &self.registry.frames[&frame_id];
        let kind = reply.message.get("type")?.as_str()?;
        if frame.token() != Some(&reply.token)
            || !is_nap_response(kind)
            || !frame.exposes(kind)
            || !self.check_binding(frame_id)
        {
            return None;
        }
        Some(FrameDelivery {
            frame_id,
            message: reply.message,
        })
    }

    /// Insert a host event into the runtime's local relay buffer. Return only
    /// events for matching subscriptions on live, authorized ports.
    pub fn inject_event(&mut self, topic: &str, payload: &Value) -> Vec<FrameDelivery> {
        if !self.check_runtime() {
            return Vec::new();
        }
        let replies = self.runtime.inject_event(topic, payload);
        self.route(replies)
    }

    /// Announce sign-in, user switch or sign-out. Use an empty string on
    /// disconnect. A malformed public key produces no notification.
    pub fn publish_identity_changed(&mut self, pubkey: &str) -> Vec<FrameDelivery> {
        if !pubkey.is_empty()
            && (pubkey.len() != 64 || !pubkey.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Vec::new();
        }
        self.publish(&json!({"type": "identity.changed", "pubkey": pubkey}))
    }

    /// Broadcast a NAP-THEME value after changing the host's active theme.
    /// A theme without all three required color strings is ignored.
    pub fn publish_theme(&mut self, theme: &Value) -> Vec<FrameDelivery> {
        if !["background", "text", "primary"]
            .iter()
            .all(|key| theme["colors"][key].is_string())
        {
            return Vec::new();
        }
        self.publish(&json!({"type": "theme.changed", "theme": theme}))
    }

    fn publish(&mut self, message: &Value) -> Vec<FrameDelivery> {
        if !self.check_runtime() {
            return Vec::new();
        }
        let replies = self
            .registry
            .frame_ids()
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|id| self.eligible_push(id, message))
            .collect();
        self.route(replies)
    }

    pub(super) fn eligible_push(&mut self, frame_id: FrameId, message: &Value) -> Option<Delivery> {
        if !self.is_bound(frame_id) {
            return None;
        }
        self.runtime
            .send_to_eligible_napplet(self.registry.get_window_id(frame_id)?, message)
    }
}

impl Frame {
    fn exposes(&self, message_type: &str) -> bool {
        message_type
            .split_once('.')
            .is_some_and(|(domain, _)| self.environment.capabilities.supports(domain))
    }
}
