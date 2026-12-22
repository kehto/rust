//! Reply routes owned exclusively by the runtime side of the service link.

use super::{SERVICE_ROUTES_EVICTED_WARNING_ID, relay_execution_failure};
use kehto_runtime::{ApprovalSignal, ServiceEndpoint, ServiceRuntimeContext};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

pub(super) const UNAVAILABLE: &str = "relay service unavailable";

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Operation {
    Subscription(String),
    Publish(String),
    PublishEncrypted(String),
}

impl Operation {
    fn capability(&self) -> &'static str {
        match self {
            Self::Subscription(_) => "relay:read",
            Self::Publish(_) | Self::PublishEncrypted(_) => "relay:write",
        }
    }

    fn request(message: &Value) -> Option<Self> {
        match message["type"].as_str()? {
            "relay.subscribe" | "relay.close" => {
                Some(Self::Subscription(message["subId"].as_str()?.into()))
            }
            "relay.publish" => Some(Self::Publish(message["id"].as_str()?.into())),
            "relay.publishEncrypted" => {
                Some(Self::PublishEncrypted(message["id"].as_str()?.into()))
            }
            _ => None,
        }
    }

    fn reply(message: &Value) -> Option<(Self, bool)> {
        let kind = message["type"].as_str()?;
        match kind {
            "relay.event" | "relay.eose" | "relay.closed" => Some((
                Self::Subscription(message["subId"].as_str()?.into()),
                kind == "relay.closed",
            )),
            "relay.publish.result" => Some((Self::Publish(message["id"].as_str()?.into()), true)),
            "relay.publishEncrypted.result" => {
                Some((Self::PublishEncrypted(message["id"].as_str()?.into()), true))
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Origin {
    endpoint: ServiceEndpoint,
    context: ServiceRuntimeContext,
}

impl Origin {
    pub(super) fn capture(context: &ServiceRuntimeContext, window: &str) -> Option<Self> {
        Some(Self {
            endpoint: context.endpoint(window)?,
            context: context.clone(),
        })
    }

    fn allows(&self, window: &str, operation: &Operation) -> bool {
        self.endpoint.is_same_registration()
            && self.context.has_capability(window, operation.capability())
    }
}

struct Execution {
    sequence: u64,
    operation: Operation,
    signal: ApprovalSignal,
    recipient: Option<Origin>,
    failure: Value,
}

impl Execution {
    fn allowed(&self, window: &str) -> bool {
        !self.signal.aborted()
            && self
                .recipient
                .as_ref()
                .is_none_or(|origin| origin.allows(window, &self.operation))
    }
}

struct Request {
    window: String,
    recipient: Option<Origin>,
}

// A fallback is valid only for ordinary request tickets issued during this
// same window lifetime. The earliest sequence changes after each retirement.
struct Latest {
    earliest: u64,
    recipient: Option<Origin>,
}

#[derive(Clone)]
pub(super) struct Ticket {
    sequence: u64,
    execution: Option<Weak<Execution>>,
    fallback: bool,
}

impl Ticket {
    pub(super) fn can_dispatch(&self, window: &str, recipient: &Option<Origin>) -> bool {
        if let Some(execution) = &self.execution {
            // Dropping the route cancels a queued operation, including when a
            // capability is regranted before the worker reaches the request.
            return execution
                .upgrade()
                .is_some_and(|active| active.allowed(window));
        }
        recipient
            .as_ref()
            .is_none_or(|origin| origin.endpoint.is_current())
    }

    pub(super) fn poll(sequence: u64) -> Self {
        Self {
            sequence,
            execution: None,
            fallback: true,
        }
    }
}

#[derive(Default)]
pub(super) struct Routes {
    requests: BTreeMap<u64, Request>,
    executions: BTreeMap<(String, Operation), Arc<Execution>>,
    latest: BTreeMap<String, Latest>,
    pub(super) sequence: u64,
    warned: bool,
}

impl Routes {
    pub(super) fn open(
        &mut self,
        window: &str,
        message: &Value,
        recipient: Option<Origin>,
        execute: Option<&ApprovalSignal>,
        limit: usize,
    ) -> Option<Ticket> {
        self.sequence += 1;
        let sequence = self.sequence;
        let closing = message["type"] == "relay.close";
        if let Some(signal) = execute {
            // An uncorrelated execution could leave a subscription or network
            // operation running without a route for cancellation or failure.
            let operation = Operation::request(message)?;
            let failure = relay_execution_failure(message, UNAVAILABLE)?;
            let key = (window.to_owned(), operation.clone());
            let route = Arc::new(Execution {
                sequence,
                operation,
                signal: signal.clone(),
                recipient,
                failure,
            });
            let execution = Arc::downgrade(&route);
            self.executions.insert(key, route);
            return Some(Ticket {
                sequence,
                execution: Some(execution),
                fallback: false,
            });
        }
        if closing && let Some(operation) = Operation::request(message) {
            self.executions.remove(&(window.to_owned(), operation));
        }
        // A close is sent through a no-op callback. It cannot replace the
        // latest request route or carry an earlier request's late reply.
        if !closing {
            let latest = self.latest.entry(window.into()).or_insert(Latest {
                earliest: sequence,
                recipient: None,
            });
            // A lease can expire before its lifecycle callback is processed.
            // Never use a fresh endpoint for a ticket issued to an earlier one.
            if latest
                .recipient
                .as_ref()
                .is_some_and(|origin| !origin.endpoint.is_current())
            {
                latest.earliest = sequence;
            }
            latest.recipient = recipient.clone();
        }
        self.requests.insert(
            sequence,
            Request {
                window: window.into(),
                recipient,
            },
        );
        if self.requests.len() > limit {
            self.requests.pop_first();
            if !self.warned {
                self.warned = true;
                eprintln!(
                    "[{SERVICE_ROUTES_EVICTED_WARNING_ID}] Increase maxPendingServiceRequests above {limit} to keep older routes. Late replies use the same window's latest route. Warned once per service."
                );
            }
        }
        Some(Ticket {
            sequence,
            execution: None,
            fallback: !closing,
        })
    }

    /// Check the exact route of a synchronous response. For a service poll,
    /// the sequence names the last command sent before the poll, so a newer
    /// subscription with the same subId cannot inherit a queued event.
    pub(super) fn deliver(
        &mut self,
        window: &str,
        ticket: &Ticket,
        response: Value,
        from_poll: bool,
        send: &mut dyn FnMut(&str, Value),
    ) {
        if let Some((operation, terminal)) = Operation::reply(&response) {
            let key = (window.to_owned(), operation);
            let Some(entry) = self.executions.get(&key) else {
                return;
            };
            if entry.sequence > ticket.sequence
                || (!from_poll && (ticket.execution.is_none() || entry.sequence != ticket.sequence))
                || !entry.allowed(window)
            {
                return;
            }
            if terminal {
                self.executions.remove(&key);
            }
            // Runtime::drain_deliveries routes these through the live relay
            // handler, which checks the granted subscription or publication.
            send(window, response);
            return;
        }
        if !ticket.fallback {
            return;
        }
        let direct = self
            .requests
            .get(&ticket.sequence)
            .filter(|route| !from_poll && route.window == window);
        let fallback = self
            .latest
            .get(window)
            .filter(|route| ticket.fallback && route.earliest <= ticket.sequence);
        let Some(recipient) = direct
            .map(|r| &r.recipient)
            .or_else(|| fallback.map(|r| &r.recipient))
        else {
            return;
        };
        match recipient {
            // The original request authorized its reply. A service's polled
            // pushes require the runtime's separate push capability check.
            Some(origin) if !from_poll => {
                origin.endpoint.reply(response);
            }
            Some(origin) if !origin.endpoint.is_current() => {}
            _ => send(window, response),
        }
    }

    pub(super) fn retire(&mut self, window: &str, capability: Option<&str>) {
        // The runtime retires affected grant leases before notifying handlers.
        let unaffected = |origin: &Option<Origin>| {
            capability.is_some() && origin.as_ref().is_some_and(|o| o.endpoint.is_current())
        };
        self.requests
            .retain(|_, route| route.window != window || unaffected(&route.recipient));
        self.latest
            .retain(|owner, route| owner != window || unaffected(&route.recipient));
        // An unrelated capability change must not orphan a live subscription.
        self.executions.retain(|(owner, operation), _| {
            owner != window || capability.is_some_and(|cap| operation.capability() != cap)
        });
    }

    pub(super) fn prune_cancelled(&mut self) {
        self.executions.retain(|_, entry| !entry.signal.aborted());
    }

    pub(super) fn retire_all(&mut self) {
        // Do not reset the serial. Queued replies from this attachment may
        // still arrive after the host registers the same handler again.
        self.requests.clear();
        self.latest.clear();
        self.executions.clear();
    }

    pub(super) fn fail(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.requests.clear();
        self.latest.clear();
        for ((window, _), execution) in std::mem::take(&mut self.executions) {
            if execution.allowed(&window) {
                send(&window, execution.failure.clone());
            }
        }
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.requests.len(), self.executions.len())
    }
}
