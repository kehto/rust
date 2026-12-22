//! Inspect one mock and advance its deterministic delivery queue.

use super::{Engine, MockSentEnvelope};
use crate::domains;
use kehto_runtime::ServiceRuntimeContext;
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard};

/// Inspection and simulation controls shared by all clones of a service.
#[derive(Clone)]
pub struct MockControls {
    pub(crate) engine: Arc<Mutex<Engine>>,
    pub(super) routes: Arc<Vec<String>>,
}

impl MockControls {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().expect("mock simulation")
    }
    /// Snapshot of the live domain state.
    pub fn state(&self) -> Value {
        let e = self.lock();
        let mut state = e.data.clone();
        if let Some(fields) = state.as_object_mut() {
            match e.domain.as_str() {
                "torrent" | "soulseek" | "nzb" | "pow" => {
                    domains::transfer_snapshot(&e.domain, fields)
                }
                "hashtree" => {
                    fields.remove("_digests");
                }
                "media" => {
                    fields.remove("_tickAt");
                }
                "dm" | "gamepad" | "webrtc" | "serial" | "ble" => {
                    fields.remove("_order");
                    fields.remove("_tickAt");
                }
                "cvm" => {
                    fields.remove("_cvm");
                }
                _ => {}
            }
        }
        state
    }
    /// Exact supported inbound message types.
    pub fn routes(&self) -> &[String] {
        &self.routes
    }
    /// Dispatches received since construction or reset, across all clones.
    /// Includes silent and unknown requests. A runtime denial before handler
    /// dispatch leaves this counter unchanged.
    pub fn calls(&self) -> usize {
        self.lock().calls
    }
    /// All successful deliveries in order.
    pub fn sent(&self) -> Vec<MockSentEnvelope> {
        self.lock().mailbox.lock().sent.clone()
    }
    /// Runtime context, when attached through a service registry.
    pub fn runtime(&self) -> Option<ServiceRuntimeContext> {
        self.lock().mailbox.lock().runtime.clone()
    }
    /// Current virtual time in milliseconds.
    pub fn now(&self) -> u64 {
        self.lock().now_ms
    }
    /// Advance the simulation and deliver due messages in deadline order.
    pub fn advance_by(&self, ms: u64) -> Vec<MockSentEnvelope> {
        let mut e = self.lock();
        let mut previous = e.now_ms;
        let now = previous.saturating_add(ms);
        e.now_ms = now;
        e.store.set_time(now);
        let before = e.mailbox.lock().sent.len();
        let domain = e.domain.clone();
        if domain == "gamepad" {
            domains::advance_gamepad(&mut e);
        }
        e.pending.sort_by_key(|item| item.due);
        let count = e.pending.partition_point(|item| item.due <= now);
        let due = e.pending.drain(..count).collect::<Vec<_>>();
        for mut item in due {
            // Earlier domain timers fire before a delayed response. Replies
            // queued for the same deadline retain request order.
            let earlier = item.due.saturating_sub(1);
            if earlier > previous {
                e.now_ms = earlier;
                domains::advance_clock(&domain, &mut e, previous);
                previous = earlier;
            }
            e.now_ms = item.due;
            if domains::on_due(
                &domain,
                &mut e.data,
                &mut item.message,
                &item.target.window_id,
                item.due,
                item.push,
            ) {
                item.target.send(item.message, item.push);
            }
        }
        e.now_ms = now;
        domains::advance_clock(&domain, &mut e, previous);
        e.mailbox.lock().sent[before..].to_vec()
    }
    /// Clear the call count, deliveries, subscriptions and scheduled work and restore the seed.
    pub fn reset(&self) {
        let mut e = self.lock();
        (e.data, e.rng) = e.definition.initialize(&e.options);
        e.calls = 0;
        e.listeners.clear();
        e.pending.clear();
        e.now_ms = e.options.now_ms;
        if e.owns_store {
            e.store.reset();
            e.store.set_time(e.now_ms);
        }
        let mut delivery = e.mailbox.lock();
        delivery.windows.clear();
        delivery.sent.clear();
    }
}
