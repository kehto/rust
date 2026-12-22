use super::{Dispatch, INC_CHANNEL_DELIVERY_FAILED, IncDelivery, endpoints::Endpoint};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

/// Both entries in the per-window index share one immutable open-time decision.
pub(super) struct Channel {
    pub id: String,
    pub opener: Arc<Endpoint>,
    pub target: Arc<Endpoint>,
}

impl Channel {
    fn ends(&self, window: &str) -> (&Endpoint, &Endpoint) {
        if window == self.opener.owner.window_id() {
            (&self.opener, &self.target)
        } else {
            (&self.target, &self.opener)
        }
    }

    fn closed(&self, reason: Option<&str>) -> Value {
        let mut message = json!({"type": "inc.channel.closed", "channelId": self.id});
        if let Some(reason) = reason {
            message["reason"] = Value::from(reason);
        }
        message
    }
}

#[derive(Default)]
pub(super) struct Channels {
    // Lists and broadcast fan-out preserve open order. Each list has a strict
    // bound, including inbound connections, so no global channel scan is needed.
    by_window: HashMap<String, Vec<Arc<Channel>>>,
}

impl Channels {
    fn links(&self, window: &str) -> &[Arc<Channel>] {
        self.by_window.get(window).map_or(&[], Vec::as_slice)
    }

    pub fn full(&self, window: &str) -> bool {
        self.links(window).len() >= super::INC_MAX_CHANNELS_PER_WINDOW
    }

    pub fn open(
        &mut self,
        request: &mut Dispatch<'_>,
        channel: Channel,
    ) -> Result<(), &'static str> {
        // Queue the target's handle first. The exclusive borrow prevents
        // another dispatch until both handoffs have completed.
        let target = channel.target.owner.window_id();
        if !request.send(
            target,
            json!({
                "type": "inc.channel.opened", "channelId": channel.id, "peer": channel.opener.id
            }),
        ) {
            return Err("target unavailable");
        }
        if !request.reply(json!({
            "type": "inc.channel.open.result", "id": request.field("id"),
            "channelId": channel.id, "peer": channel.target.id
        })) {
            // Only the target received a handle. Never send a terminal record
            // ahead of a handle to an opener that missed its result.
            request.send(target, channel.closed(None));
            return Ok(());
        }
        let channel = Arc::new(channel);
        if request.window != channel.target.owner.window_id() {
            self.by_window
                .entry(channel.target.owner.window_id().to_owned())
                .or_default()
                .push(Arc::clone(&channel));
        }
        self.by_window
            .entry(request.window.to_owned())
            .or_default()
            .push(channel);
        Ok(())
    }

    fn remove(
        &mut self,
        channel: &Channel,
        destroyed: Option<&str>,
        reason: Option<&str>,
    ) -> Vec<IncDelivery> {
        let mut notices = Vec::new();
        for window in [
            channel.opener.owner.window_id(),
            channel.target.owner.window_id(),
        ] {
            if let Some(links) = self.by_window.get_mut(window) {
                links.retain(|other| other.id != channel.id);
                if links.is_empty() {
                    self.by_window.remove(window);
                }
            }
            if Some(window) != destroyed {
                notices.push((window.to_owned(), channel.closed(reason)));
            }
        }
        notices
    }

    pub fn remove_window(&mut self, window: &str, destroyed: bool) -> Vec<IncDelivery> {
        let mut deliveries = Vec::new();
        for channel in self.links(window).to_vec() {
            deliveries.extend(self.remove(
                &channel,
                destroyed.then_some(window),
                destroyed.then_some("peer destroyed"),
            ));
        }
        deliveries
    }

    pub fn list(&self, request: &mut Dispatch<'_>) {
        let mut entries = Vec::new();
        for channel in self.links(request.window) {
            let (source, peer) = channel.ends(request.window);
            if source.owner == request.token && request.sessions.is_current(&peer.owner) {
                entries.push(json!({"id": channel.id, "peer": peer.id}));
            }
        }
        request.reply(json!({
            "type": "inc.channel.list.result", "id": request.field("id"), "channels": entries
        }));
    }

    pub fn close(&mut self, request: &mut Dispatch<'_>) {
        let channel = self
            .links(request.window)
            .iter()
            .find(|c| {
                c.id == request.field("channelId")
                    && c.ends(request.window).0.owner == request.token
            })
            .cloned();
        if let Some(channel) = channel {
            let (_, peer) = channel.ends(request.window);
            let notices = if request.sessions.is_current(&peer.owner) {
                self.remove(&channel, None, None)
            } else {
                self.remove(
                    &channel,
                    Some(peer.owner.window_id()),
                    Some("peer destroyed"),
                )
            };
            for (window, notice) in notices {
                request.send(&window, notice);
            }
        }
    }

    pub fn forward(&mut self, request: &mut Dispatch<'_>, broadcast: bool) {
        let mut fits = None;
        // A failed handoff closes only its own channel. Take a snapshot first
        // so removing a channel never skips a later broadcast recipient.
        for channel in self.links(request.window).to_vec() {
            let (source, peer) = channel.ends(request.window);
            if source.owner != request.token {
                continue;
            }
            let target = peer.owner.window_id();
            // NAP-INC excludes the broadcaster even when a host allows opening
            // a channel to one's own endpoint, as kehto/web does.
            if (broadcast && target == request.window)
                || (!broadcast && channel.id != request.field("channelId"))
            {
                continue;
            }
            let notices = if !request.sessions.is_current(&peer.owner) {
                self.remove(&channel, Some(target), Some("peer destroyed"))
            } else if !*fits.get_or_insert_with(|| request.payload_fits())
                || !request.send_event(
                    target,
                    json!({
                        "type": "inc.channel.event", "channelId": channel.id, "sender": source.id
                    }),
                )
            {
                self.remove(&channel, None, Some(INC_CHANNEL_DELIVERY_FAILED))
            } else {
                continue;
            };
            for (window, notice) in notices {
                request.send(&window, notice);
            }
        }
    }
}
