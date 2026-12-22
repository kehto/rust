//! Resolve a deferred NIP-65 read on the host's executor. Scoped execution waits
//! for one immutable plan. Trusted host reads can start with a fallback tier.

use super::{
    outbox_types::*,
    readers::OutboxReader,
    router::{RelayPoolOutboxRouter, TIMEOUT, authors},
};
use serde_json::Value;
use std::{
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

pub(super) struct Discovery {
    pub router: RelayPoolOutboxRouter,
    owners: Vec<String>,
    hints: Vec<String>,
    input: std::sync::mpsc::Receiver<
        Result<std::collections::BTreeMap<String, RelayListEntry>, String>,
    >,
    start: Instant,
    timeout: Duration,
}

impl Discovery {
    pub fn poll(&mut self) -> Option<Result<OutboxRelayPlan, String>> {
        if self.start.elapsed() >= self.timeout {
            return Some(Err(TIMEOUT.into()));
        }
        let lists = match self.input.try_recv() {
            Ok(Ok(lists)) => lists,
            Err(TryRecvError::Empty) => return None,
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => Default::default(),
        };
        let plan =
            self.router
                .host()
                .resolve(&lists, &self.owners, OutboxDirection::Read, &self.hints);
        Some(Ok(plan))
    }
}

impl RelayPoolOutboxRouter {
    pub(super) fn begin_discovery(
        &self,
        owners: &[String],
        options: &OutboxQueryOptions,
    ) -> Option<Discovery> {
        if owners.is_empty() {
            return None;
        }
        let host = self.host();
        let start = Instant::now();
        let timeout = Duration::from_millis(options.timeout_ms.unwrap_or(host.default_timeout_ms));
        let load = host.load_relay_lists_async.clone()?;
        let (reply, input) = super::RelayReply::channel(host.on_deliveries_pending.clone());
        drop(host);
        load(owners, reply);
        Some(Discovery {
            router: Self(self.0.clone()),
            owners: owners.to_owned(),
            hints: options.relays.clone(),
            input,
            start,
            timeout,
        })
    }

    pub(super) fn direct(
        &self,
        filters: &[Value],
        options: &OutboxQueryOptions,
        live: bool,
    ) -> OutboxReader {
        let keys = authors(filters, &options.authors);
        let pending = self.begin_discovery(&keys, options);
        let mut host = self.host();
        let lists = if pending.is_none() {
            host.lookup(&keys)
        } else {
            Default::default()
        };
        let mut plan = host.resolve(&lists, &keys, OutboxDirection::Read, &options.relays);
        if pending.is_some() {
            plan.missing_authors.clear();
        }
        // Direct host reads prefer validated hints. An authorless bounded
        // query also searches fallback relays. Live reads stay on the hints.
        let hinted = |url: &String| plan.routing[url].0 == OutboxRelayOrigin::Hint;
        if plan.relays.iter().any(hinted) {
            if live || !keys.is_empty() {
                plan.relays
                    .retain(|url| plan.routing[url].0 != OutboxRelayOrigin::Fallback);
            }
            plan.relays.sort_by_key(|url| !hinted(url));
        }
        let mut reader = OutboxReader::open(&mut host, filters, options, &plan, Default::default());
        reader.discovery = pending;
        reader
    }
}
