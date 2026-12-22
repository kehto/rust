//! Poll relay callbacks on a host-owned executor. Each reader owns its receiver,
//! so late callbacks cannot reach a new operation with the same applet ID.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
    time::{Duration, Instant},
};

use indexmap::IndexMap;
use kehto_runtime::{
    ApprovalSignal, RelaySubscriptionHandle, create_relay_event_result_with_hints,
    matches_any_filter,
};
use serde_json::Value;

use super::{
    RelayDelivery,
    delivery::{BUFFER_LIMIT, DeliveryQueue},
    discovery::Discovery,
    outbox_types::*,
    router::{POLICY_DENIED, RelayPoolOutboxRouterOptions, TIMEOUT, UNAVAILABLE, authors},
};

struct Observation {
    event: Value,
    relays: Vec<String>,
}

impl Observation {
    fn result(&self) -> Value {
        create_relay_event_result_with_hints(self.event.clone(), &self.relays)
    }
}

pub(super) struct OutboxReader {
    pub discovery: Option<Discovery>,
    attempted: HashSet<String>,
    queue: Option<DeliveryQueue<(String, RelayDelivery)>>,
    handles: BTreeMap<String, RelaySubscriptionHandle>,
    eosed: HashSet<String>,
    signal: ApprovalSignal,
    filters: Vec<Value>,
    verify: OutboxVerifier,
    start: Instant,
    timeout: Duration,
    limit: Option<usize>,
    backfilled: usize,
    live_ids: HashSet<String>,
    observations: IndexMap<String, Observation>,
    incomplete: bool,
    settled: Option<OutboxResult>,
}

impl OutboxReader {
    pub fn open(
        host: &mut RelayPoolOutboxRouterOptions,
        filters: &[Value],
        options: &OutboxQueryOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Self {
        let start = Instant::now();
        let mut reader = Self {
            queue: Some(DeliveryQueue::new(host.on_deliveries_pending.clone())),
            discovery: None,
            attempted: HashSet::new(),
            handles: BTreeMap::new(),
            eosed: HashSet::new(),
            signal,
            filters: filters.to_owned(),
            verify: host.verify_event.clone(),
            start,
            timeout: Duration::from_millis(options.timeout_ms.unwrap_or(host.default_timeout_ms)),
            limit: options.limit,
            backfilled: 0,
            live_ids: HashSet::new(),
            observations: IndexMap::new(),
            incomplete: false,
            settled: None,
        };
        reader.attach(host, plan, &authors(filters, &options.authors));
        reader
    }

    fn attach(
        &mut self,
        host: &mut RelayPoolOutboxRouterOptions,
        plan: &OutboxRelayPlan,
        owners: &[String],
    ) {
        self.incomplete |= plan.partial || !plan.missing_authors.is_empty();
        let origin = match plan.source {
            OutboxRelaySource::Fallback => OutboxRelayOrigin::Fallback,
            OutboxRelaySource::Nip65 => OutboxRelayOrigin::Nip65,
            _ => OutboxRelayOrigin::Hint,
        };
        let default_route = (origin, owners.to_owned());
        if let Some(queue) = &self.queue
            && !self.signal.aborted()
            && host.relay_pool.is_available()
        {
            for url in &plan.relays {
                if self.signal.aborted() || !self.attempted.insert(url.clone()) {
                    continue;
                }
                if !host.allowed(url) {
                    self.incomplete = true;
                    continue;
                }
                let (origin, owners) = plan.routing.get(url).unwrap_or(&default_route);
                let source = url.clone();
                let callback = queue.callback(move |item| (source.clone(), item));
                match host.relay_pool.subscribe(
                    &self.filters,
                    std::slice::from_ref(url),
                    callback,
                    *origin,
                    owners,
                ) {
                    Ok(handle) => {
                        self.handles.insert(url.clone(), handle);
                    }
                    Err(_) => self.incomplete = true,
                }
            }
        }
    }

    fn discover(&mut self) {
        if let Some(mut pending) = self.discovery.take() {
            match pending.poll() {
                None => self.discovery = Some(pending),
                Some(Err(_)) => self.incomplete = true,
                Some(Ok(mut plan)) => {
                    plan.relays
                        .retain(|url| plan.routing[url].0 == OutboxRelayOrigin::Nip65);
                    self.attach(&mut pending.router.host(), &plan, &[]);
                }
            }
        }
    }

    fn release(&mut self) {
        self.queue = None;
        self.discovery = None;
        self.handles.clear();
    }

    fn exhausted(&self) -> bool {
        self.discovery.is_none() && self.handles.keys().all(|url| self.eosed.contains(url))
    }

    fn overflowed(&self) -> bool {
        self.queue.as_ref().is_some_and(DeliveryQueue::overflowed)
    }

    fn poll_ready(&mut self, live: bool, sink: &mut dyn FnMut(Value)) {
        // Do not call a host waker while discovery holds the router lock.
        if let Some(queue) = &self.queue {
            queue.pause_wakes();
        }
        self.discover();
        if let Some(queue) = &self.queue {
            queue.begin_drain();
        }
        for _ in 0..BUFFER_LIMIT {
            if self.signal.aborted() || (!live && self.exhausted()) {
                return;
            }
            let Some((source, item)) = self.queue.as_ref().and_then(DeliveryQueue::pop) else {
                return;
            };
            // A transport may have delivered synchronously before failing to subscribe.
            if !self.handles.contains_key(&source) {
                continue;
            }
            match item {
                RelayDelivery::Eose => {
                    self.eosed.insert(source);
                }
                RelayDelivery::Closed(_) => {
                    self.handles.remove(&source);
                    self.incomplete |= !self.eosed.contains(&source);
                }
                RelayDelivery::Event { event, .. } => {
                    if event["id"].is_string()
                        && matches_any_filter(&event, &self.filters)
                        && (self.verify)(&event)
                        && !self.signal.aborted()
                    {
                        self.observe(source, event, live, sink);
                    }
                }
            }
        }
    }

    fn observe(&mut self, source: String, event: Value, live: bool, sink: &mut dyn FnMut(Value)) {
        let id = event["id"].as_str().unwrap_or_default();
        if live {
            if !self.eosed.contains(&source) && self.start.elapsed() < self.timeout {
                if self.limit.is_some_and(|max| self.backfilled >= max) {
                    return;
                }
                if !self.live_ids.contains(id) {
                    self.backfilled += 1;
                }
            }
            if self.live_ids.insert(id.to_owned()) {
                sink(create_relay_event_result_with_hints(event, &[source]));
            }
        } else if let Some(seen) = self.observations.get_mut(id) {
            // Only claim URLs that actually supplied a verified copy. Hints
            // inside an untrusted transport payload are not observations.
            if !seen.relays.contains(&source) {
                seen.relays.push(source);
            }
        } else {
            let id = id.to_owned();
            let seen = Observation {
                event,
                relays: vec![source],
            };
            let result = seen.result();
            self.observations.insert(id, seen);
            sink(result);
        }
    }

    fn aggregate(&mut self, timed_out: bool) -> OutboxResult {
        if self.signal.aborted() {
            return OutboxResult::failure(POLICY_DENIED, false);
        }
        if self.handles.is_empty() && self.eosed.is_empty() && self.observations.is_empty() {
            return OutboxResult::failure(UNAVAILABLE, true);
        }
        if timed_out && self.eosed.is_empty() && self.observations.is_empty() {
            return OutboxResult::failure(TIMEOUT, true);
        }
        let mut events: Vec<_> = self
            .observations
            .values()
            .map(Observation::result)
            .collect();
        if let Some(limit) = self.limit.filter(|limit| events.len() > *limit) {
            events.sort_by_key(|r| Reverse(r["event"]["created_at"].as_u64().unwrap_or_default()));
            events.truncate(limit);
        }
        OutboxResult {
            events,
            incomplete: self.incomplete || self.overflowed() || !self.exhausted(),
            error: None,
        }
    }

    fn finish(&mut self, timed_out: bool) -> OutboxResult {
        if let Some(previous) = &self.settled {
            return previous.clone();
        }
        let result = self.aggregate(timed_out);
        self.observations.clear();
        self.release();
        self.settled = Some(result.clone());
        result
    }
}

impl OutboxQueryStream for OutboxReader {
    fn poll(&mut self, sink: &mut OutboxQueryStreamSink<'_>) -> Option<OutboxResult> {
        self.poll_ready(false, sink);
        let expired = self.start.elapsed() >= self.timeout;
        if self.exhausted() || self.overflowed() || self.signal.aborted() || expired {
            return Some(self.finish(expired));
        }
        None
    }

    fn close(&mut self) -> OutboxResult {
        self.incomplete = true;
        self.finish(false)
    }
}

impl OutboxRouterSubscription for OutboxReader {
    fn poll(&mut self, sink: &mut dyn OutboxSubscriptionSink) {
        if self.queue.is_none() {
            return;
        }
        self.poll_ready(true, &mut |result| sink.event(result));
        let reason = if self.signal.aborted() {
            POLICY_DENIED
        } else if self.overflowed() {
            "relay queue full"
        } else if self.handles.is_empty() && self.discovery.is_none() {
            UNAVAILABLE
        } else {
            return;
        };
        self.release();
        sink.closed(Some(reason));
    }

    fn close(&mut self) {
        self.release();
    }
}
