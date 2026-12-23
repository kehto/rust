//! Runtime-owned inter-napplet messaging.
//!
//! The protocol is [NAP-INC at 005a70f](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-INC.md).
//! The projection transposes convention URIs before sending a request. The
//! router treats every wire topic as opaque text. Payloads default to JSON.
//! Hosts with a richer value model can lend the router an opaque snapshot
//! through [`IncRuntime::handle_projected_message`].
//!
//! The enclosing runtime authenticates the source, enforces sender grants and
//! delivers the returned messages in order. Hosts using the standalone router
//! must also call [`IncRuntime::retire_endpoint`] before replacing a registration.

mod channels;
mod endpoints;
mod projected;

pub use projected::{ProjectedIncDelivery, ProjectedIncMessage};

use self::channels::{Channel, Channels};
use self::endpoints::Endpoints;
use crate::{SessionRegistry, SessionToken};
use indexmap::IndexSet;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// A destination window and the JSON envelope enqueued for it.
pub type IncDelivery = (String, Value);

/// The web runtime allows up to 32 simultaneous inbound and outbound channels in total.
pub const INC_MAX_CHANNELS_PER_WINDOW: usize = 32;

/// Per-payload limit in bytes of compact UTF-8 JSON, shared with the web projection.
pub const INC_MAX_PAYLOAD_BYTES: usize = 1 << 20;

/// Terminal reason when a channel event cannot be delivered.
pub const INC_CHANNEL_DELIVERY_FAILED: &str = "delivery failed";

/// Host diagnostic for a retired manifest d-tag channel target.
pub const KEHTO_INC_DTAG_TARGET_RETIRED: &str = "KEHTO_INC_DTAG_TARGET_RETIRED";

/// A topic and channel router scoped to a single runtime session.
pub struct IncRuntime {
    endpoints: Endpoints,
    topics: HashMap<String, IndexSet<SessionToken>>,
    channels: Channels,
    warned_d_tag: bool,
    warn: Box<dyn FnMut(&str) + Send>,
}

impl Default for IncRuntime {
    fn default() -> Self {
        Self {
            endpoints: Endpoints::default(),
            topics: HashMap::new(),
            channels: Channels::default(),
            warned_d_tag: false,
            warn: Box::new(|message| eprintln!("{message}")),
        }
    }
}

/// Create a router with OS-generated opaque identifiers.
///
/// ```
/// use kehto_runtime::{create_inc_runtime, SessionEntry, SessionRegistry};
/// use serde_json::json;
///
/// let mut sessions = SessionRegistry::default();
/// sessions.register(SessionEntry::new("source", "player", "a".repeat(64)));
/// sessions.register(SessionEntry::new("target", "playlist", "b".repeat(64)));
/// let mut inc = create_inc_runtime();
/// let target = inc.endpoint_id("target", &sessions).unwrap();
/// let request = json!({"type": "inc.channel.open", "id": "play", "target": target});
/// let deliveries = inc.handle_message("source", &request, &sessions, &|_, _| true);
/// assert_eq!(deliveries[0].1["type"], "inc.channel.opened");
/// assert_eq!(deliveries[1].1["type"], "inc.channel.open.result");
/// ```
pub fn create_inc_runtime() -> IncRuntime {
    IncRuntime::default()
}

// Stream compact JSON into a byte counter. Reject oversize payloads before
// allocating an encoded copy or cloning a value for any recipient.
struct RemainingBytes(usize);

impl Write for RemainingBytes {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 = self.0.checked_sub(text.len()).ok_or(fmt::Error)?;
        Ok(())
    }
}

struct Dispatch<'a> {
    window: &'a str,
    token: SessionToken,
    message: &'a Value,
    sessions: &'a SessionRegistry,
    projected_fits: Option<bool>,
    deliver: &'a mut dyn FnMut(&str, Value, bool) -> bool,
}

impl<'a> Dispatch<'a> {
    fn field(&self, name: &str) -> &'a str {
        self.message[name].as_str().unwrap_or_default()
    }

    fn send(&mut self, window: &str, message: Value) -> bool {
        self.handoff(window, message, false)
    }

    fn handoff(&mut self, window: &str, message: Value, event: bool) -> bool {
        // A transport error should affect one channel only. Hosts normally
        // signal this with false. An unwinding adapter is a failed handoff too.
        catch_unwind(AssertUnwindSafe(|| (self.deliver)(window, message, event))).unwrap_or(false)
    }

    fn reply(&mut self, message: Value) -> bool {
        self.send(self.window, message)
    }

    fn send_event(&mut self, window: &str, mut event: Value) -> bool {
        if let Some(payload) = self.message.get("payload") {
            event["payload"] = payload.clone();
        }
        self.handoff(window, event, true)
    }

    fn payload_fits(&self) -> bool {
        if let Some(fits) = self.projected_fits {
            return fits;
        }
        self.message.get("payload").is_none_or(|payload| {
            write!(RemainingBytes(INC_MAX_PAYLOAD_BYTES), "{payload}").is_ok()
        })
    }
}

impl IncRuntime {
    /// Supply 128 bits of host randomness per identifier. Return `None` if
    /// entropy is unavailable. Repeated identifiers fail after four attempts.
    pub fn with_id_source(
        mut self,
        source: impl FnMut() -> Option<[u8; 16]> + Send + 'static,
    ) -> Self {
        self.endpoints.source = Box::new(source);
        self
    }

    /// Set a host warning sink. A live d tag passed in place of an endpoint
    /// identifier produces one redacted warning per runtime.
    pub fn with_diagnostics(mut self, warn: impl FnMut(&str) + Send + 'static) -> Self {
        self.warn = Box::new(warn);
        self
    }

    /// Return the stable identifier of a registered endpoint for an explicit
    /// host peer selection. Missing or retired registrations have no address.
    pub fn endpoint_id(&mut self, window_id: &str, sessions: &SessionRegistry) -> Option<String> {
        self.endpoints
            .assign(window_id, sessions)
            .map(|endpoint| endpoint.id.clone())
    }

    /// Route an authenticated message into an ordered, in-memory delivery queue.
    /// The caller checks the sender's grants. `eligible(window, capability)`
    /// authorizes topic recipients and channel targets at open time.
    pub fn handle_message(
        &mut self,
        window_id: &str,
        message: &Value,
        sessions: &SessionRegistry,
        eligible: &dyn Fn(&str, &str) -> bool,
    ) -> Vec<IncDelivery> {
        let mut deliveries = Vec::new();
        self.handle_message_with_delivery(
            window_id,
            message,
            sessions,
            eligible,
            &mut |window, envelope| {
                deliveries.push((window.to_owned(), envelope));
                true
            },
        );
        deliveries
    }

    /// Route directly to a fallible queue. Return `false` from `deliver` if the
    /// destination could not receive the message. An unreachable channel target
    /// fails the open, and an undeliverable event ends only the affected channel.
    pub fn handle_message_with_delivery(
        &mut self,
        window_id: &str,
        message: &Value,
        sessions: &SessionRegistry,
        eligible: &dyn Fn(&str, &str) -> bool,
        deliver: &mut dyn FnMut(&str, Value) -> bool,
    ) {
        let Some(token) = sessions.token(window_id) else {
            return;
        };
        if !has_inc(sessions, window_id) {
            return;
        }
        let request = Dispatch {
            window: window_id,
            message,
            token,
            sessions,
            projected_fits: None,
            deliver: &mut |window, envelope, _| deliver(window, envelope),
        };
        self.route(request, eligible);
    }

    fn route(&mut self, mut request: Dispatch<'_>, eligible: &dyn Fn(&str, &str) -> bool) {
        match request.field("type") {
            "inc.subscribe" => self.subscribe(&mut request),
            "inc.unsubscribe" => self.unsubscribe(&request.token, request.field("topic")),
            "inc.emit" => self.emit(&mut request, eligible),
            "inc.channel.open" => {
                if let Err(error) = self.open(&mut request, eligible) {
                    request.reply(json!({
                        "type": "inc.channel.open.result", "id": request.field("id"), "error": error
                    }));
                }
            }
            "inc.channel.emit" => self.channels.forward(&mut request, false),
            "inc.channel.broadcast" => self.channels.forward(&mut request, true),
            "inc.channel.list" => self.channels.list(&mut request),
            "inc.channel.close" => self.channels.close(&mut request),
            _ => {}
        }
    }

    fn subscribe(&mut self, request: &mut Dispatch<'_>) {
        let topic = request.field("topic");
        let mut reply = json!({"type": "inc.subscribe.result", "id": request.field("id")});
        if topic.is_empty() {
            reply["error"] = Value::from("missing topic");
        } else {
            // The binding owns independent listeners. One subscribed window
            // gets a single event and fans it out to its active listeners.
            self.topics
                .entry(topic.to_owned())
                .or_default()
                .insert(request.token.clone());
        }
        request.reply(reply);
    }

    fn unsubscribe(&mut self, token: &SessionToken, topic: &str) {
        if let Some(members) = self.topics.get_mut(topic) {
            members.shift_remove(token);
            if members.is_empty() {
                self.topics.remove(topic);
            }
        }
    }

    fn emit(&mut self, request: &mut Dispatch<'_>, eligible: &dyn Fn(&str, &str) -> bool) {
        let topic = request.field("topic");
        let Some(members) = self.topics.get(topic) else {
            return;
        };
        if !request.payload_fits() {
            return;
        }
        let Some(sender) = self.endpoints.assign(request.window, request.sessions) else {
            return;
        };
        for member in members {
            if member.window_id() != request.window
                && request.sessions.is_current(member)
                && eligible(member.window_id(), "relay:read")
            {
                request.send_event(
                    member.window_id(),
                    json!({"type": "inc.event", "topic": topic, "sender": sender.id}),
                );
            }
        }
    }

    fn open(
        &mut self,
        request: &mut Dispatch<'_>,
        eligible: &dyn Fn(&str, &str) -> bool,
    ) -> Result<(), &'static str> {
        let selected = request.field("target");
        let Some(target) = self.endpoints.resolve(selected, request.sessions) else {
            self.diagnose_d_tag(selected, request.sessions);
            return Err("target not found");
        };
        let opener = self
            .endpoints
            .assign(request.window, request.sessions)
            .ok_or("endpoint unavailable")?;
        if !has_inc(request.sessions, target.owner.window_id())
            || !eligible(target.owner.window_id(), "relay:read")
        {
            return Err("target denied");
        }
        if self.channels.full(request.window) || self.channels.full(target.owner.window_id()) {
            return Err("channel limit reached");
        }
        let id = self.endpoints.mint().ok_or("channel unavailable")?;
        self.channels.open(request, Channel { id, opener, target })
    }

    fn diagnose_d_tag(&mut self, target: &str, sessions: &SessionRegistry) {
        if !self.warned_d_tag
            && !target.is_empty()
            && sessions
                .get_all_entries()
                .iter()
                .any(|entry| entry.d_tag == target)
        {
            self.warned_d_tag = true;
            (self.warn)(&format!(
                "[{KEHTO_INC_DTAG_TARGET_RETIRED}] inc.channel.open rejected a manifest d tag. Use an endpoint identifier from inc.event sender or Runtime::get_inc_endpoint_id. Warns once per runtime."
            ));
        }
    }

    fn forget_subscriptions(&mut self, window: &str) {
        self.topics.retain(|_, members| {
            members.retain(|member| member.window_id() != window);
            !members.is_empty()
        });
    }

    /// Drop subscriptions and close channels, notifying each surviving peer.
    /// The endpoint ID remains stable while the session is registered.
    pub fn destroy_window(&mut self, window_id: &str) -> Vec<IncDelivery> {
        self.forget_subscriptions(window_id);
        self.channels.remove_window(window_id, true)
    }

    /// Revoke open-time authority and notify both ends of each channel.
    pub fn revoke_window(&mut self, window_id: &str) -> Vec<IncDelivery> {
        self.forget_subscriptions(window_id);
        self.channels.remove_window(window_id, false)
    }

    /// End an authenticated registration. Call before removing or replacing it
    /// and forward the returned terminal notices to surviving peers.
    pub fn retire_endpoint(&mut self, window_id: &str) -> Vec<IncDelivery> {
        self.endpoints.retire(window_id);
        self.destroy_window(window_id)
    }

    /// Discard all state at the end of the runtime session.
    pub fn clear(&mut self) {
        self.topics.clear();
        self.channels = Channels::default();
        self.endpoints.clear();
    }
}

fn has_inc(sessions: &SessionRegistry, window: &str) -> bool {
    sessions
        .get_entry_by_window_id(window)
        .is_some_and(|entry| entry.allows_domain("inc"))
}
