//! Request and reply queues owned by the native runtime thread.

use super::channel::{LINK_CAPACITY, Monitor};
use kehto_runtime::{Delivery, Runtime, SessionToken};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

pub(super) struct State {
    pub(super) runtime: Runtime,
    monitor: Monitor,
    waiting: VecDeque<(SessionToken, Value)>,
    deferred: VecDeque<Delivery>,
    active: BTreeMap<String, SessionToken>,
    first_activity: Option<Instant>,
}

impl State {
    pub(super) fn new(runtime: Runtime, monitor: Monitor) -> Self {
        Self {
            runtime,
            monitor,
            waiting: VecDeque::new(),
            deferred: VecDeque::new(),
            active: BTreeMap::new(),
            first_activity: None,
        }
    }

    pub(super) fn dispatch(&mut self, token: SessionToken, message: Value) -> Vec<Delivery> {
        if !self.runtime.is_current(&token) {
            return Vec::new();
        }
        self.first_activity.get_or_insert_with(Instant::now);
        self.active.insert(token.window_id().into(), token.clone());
        self.runtime.handle_bound_message(&token, &message)
    }

    pub(super) fn submit(&mut self, token: SessionToken, message: Value) {
        self.waiting.push_back((token, message));
        self.dispatch_ready();
        if self.monitor.available() && !self.deferred.is_empty() {
            self.monitor.notify();
        }
    }

    // A worker-side prompt can hold the permission lock. Keep order until
    // the authorization check succeeds or the registration is retired.
    fn dispatch_ready(&mut self) {
        while let Some((token, message)) = self.waiting.pop_front() {
            if !self.runtime.is_current(&token) && self.runtime.is_live(&token) {
                self.waiting.push_front((token, message));
                break;
            }
            let responses = self.dispatch(token, message);
            self.deferred.extend(responses);
            if self.deferred.len() > LINK_CAPACITY {
                break;
            }
        }
        if self.waiting.len() + self.deferred.len() > LINK_CAPACITY {
            self.reset();
            self.monitor.stop(true);
        }
    }

    pub(super) fn drain(&mut self) -> Vec<Delivery> {
        self.dispatch_ready();
        let mut ready = Vec::new();
        while let Some(delivery) = self.deferred.pop_front() {
            if self.runtime.is_current(&delivery.token) {
                ready.push(delivery);
            } else if self.runtime.is_live(&delivery.token) {
                // A policy lock can become available halfway through a batch.
                // Keep later replies and fresh events behind this one.
                self.deferred.push_front(delivery);
                break;
            }
        }
        if self.deferred.is_empty() && self.monitor.available() {
            ready.extend(self.runtime.drain_deliveries());
        }
        // A capability can be revoked and granted again without replacing
        // the document. Its original delivery must stay retired.
        ready.retain(|delivery| !delivery.is_revoked());
        ready
    }

    pub(super) fn drain_activity(&mut self, interval: Duration) -> Vec<String> {
        if self
            .first_activity
            .is_none_or(|first| first.elapsed() < interval)
        {
            return Vec::new();
        }
        self.first_activity = None;
        std::mem::take(&mut self.active)
            .into_iter()
            .filter_map(|(id, token)| self.runtime.is_live(&token).then_some(id))
            .collect()
    }

    pub(super) fn reset(&mut self) {
        self.waiting.clear();
        self.deferred.clear();
        self.monitor.rearm();
    }

    pub(super) fn retire(&mut self, token: &SessionToken) -> bool {
        if !self.runtime.destroy_bound_window(token) {
            return false;
        }
        self.waiting.retain(|(source, _)| source != token);
        self.deferred.retain(|delivery| &delivery.token != token);
        self.active.remove(token.window_id());
        true
    }
}
