//! Service handlers and test controls share one live simulation.

mod controls;
mod definition;
pub use controls::MockControls;
pub use definition::*;

use crate::{EventListener, MockNostrStore, MockOptions, SeededRng, domains, store::text};
use kehto_runtime::{
    ApprovalSignal, MessageCapabilities, RelayOperationPlan, RelayPlanningServiceHandler,
    ServiceDescriptor, ServiceEndpoint, ServiceHandler, ServiceRuntimeContext,
    execute_local_relay_operation,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};

/// A message accepted by the standalone sink or attached runtime.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MockSentEnvelope {
    /// Authenticated recipient window supplied by the host.
    pub window_id: String,
    /// The exact response or push.
    pub message: Value,
}

#[derive(Default)]
struct Delivery {
    sent: Vec<MockSentEnvelope>,
    windows: BTreeSet<String>,
    runtime: Option<ServiceRuntimeContext>,
}

#[derive(Clone, Default)]
pub(crate) struct Mailbox(Arc<Mutex<Delivery>>);

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, Delivery> {
        self.0.lock().expect("mock delivery")
    }
    fn record(&self, window_id: &str, message: Value) {
        self.lock().sent.push(MockSentEnvelope {
            window_id: window_id.into(),
            message,
        });
    }
    pub(crate) fn targets(&self) -> Vec<String> {
        let state = self.lock();
        match &state.runtime {
            Some(runtime) => runtime.list_window_ids(),
            None => state.windows.iter().cloned().collect(),
        }
    }
    pub(crate) fn target(&self, window_id: &str) -> Target {
        let state = self.lock();
        Target {
            window_id: window_id.into(),
            endpoint: state.runtime.as_ref().and_then(|r| r.endpoint(window_id)),
            local: state.runtime.is_none() && state.windows.contains(window_id),
            mailbox: self.clone(),
            approval: None,
        }
    }
    pub(crate) fn push(&self, window_id: &str, message: Value) -> bool {
        self.target(window_id).send(message, true)
    }
}

/// A delayed response must address the same registration that made the request.
pub(crate) struct Target {
    window_id: String,
    endpoint: Option<ServiceEndpoint>,
    local: bool,
    mailbox: Mailbox,
    approval: Option<ApprovalSignal>,
}

impl Target {
    pub(crate) fn send(&self, message: Value, push: bool) -> bool {
        if self.approval.as_ref().is_some_and(ApprovalSignal::aborted) {
            return false;
        }
        let accepted = if let Some(endpoint) = &self.endpoint {
            if push {
                endpoint.push(message.clone())
            } else {
                endpoint.reply(message.clone())
            }
        } else {
            let state = self.mailbox.lock();
            self.local && state.runtime.is_none() && state.windows.contains(&self.window_id)
        };
        if accepted {
            self.mailbox.record(&self.window_id, message);
        }
        accepted
    }
}

pub(crate) struct Pending {
    due: u64,
    target: Target,
    pub message: Value,
    push: bool,
}

impl Pending {
    pub(crate) fn window_id(&self) -> &str {
        &self.target.window_id
    }
    pub(crate) fn deliver_reply(&self) {
        self.target.send(self.message.clone(), false);
    }
}

/// Per-request delivery, clock, store and seeded generator.
pub struct MockRouteContext<'a> {
    /// Host-provided sender identity.
    pub window_id: &'a str,
    /// The request envelope.
    pub message: &'a Value,
    /// Exact request type.
    pub route: &'a str,
    /// Simulation clock in milliseconds.
    pub now_ms: u64,
    /// Seeded generator reset with the service.
    pub rng: &'a mut SeededRng,
    /// The Nostr store shared by the environment.
    pub store: &'a MockNostrStore,
    /// Initial configuration for this domain.
    pub options: &'a MockOptions,
    pub(crate) mailbox: &'a Mailbox,
    pub(crate) listeners: &'a mut BTreeMap<(String, String), EventListener>,
    pub(crate) pending: &'a mut Vec<Pending>,
    approval: Option<&'a ApprovalSignal>,
    latency: u64,
    output: Vec<Value>,
}

/// Construct the result type of a correlated request.
pub fn result_type(request: &str) -> String {
    format!("{request}.result")
}

impl MockRouteContext<'_> {
    /// Reply with the request ID and fields supplied by this route.
    pub fn reply(&mut self, mut fields: Value) {
        fields["type"] = json!(result_type(self.route));
        if let Some(id) = self.message["id"].as_str() {
            fields["id"] = json!(id);
        }
        self.push(fields);
    }
    /// Send a string error on a conventional result envelope.
    pub fn fail(&mut self, error: &str) {
        self.fail_with(error, json!({}));
    }
    /// Send an error together with additional result fields.
    pub fn fail_with(&mut self, error: &str, mut fields: Value) {
        fields["error"] = json!(error);
        self.reply(fields);
    }
    /// Return a raw frame to this caller immediately. As in the web handler,
    /// the raw sender bypasses both simulated latency and the delivery log.
    pub fn send(&mut self, message: Value) {
        self.output.push(message);
    }
    /// Add a request-specific message to the reply stream.
    pub fn push(&mut self, message: Value) {
        if self.latency == 0 {
            self.mailbox.record(self.window_id, message.clone());
            self.send(message);
        } else {
            self.defer(self.latency, message, false);
        }
    }
    /// Deliver an asynchronous event after advancing the mock clock.
    pub fn after(&mut self, delay_ms: u64, message: Value) {
        self.defer(self.latency.saturating_add(delay_ms), message, true);
    }
    pub(crate) fn target(&self) -> Target {
        let mut target = self.mailbox.target(self.window_id);
        target.approval = self.approval.cloned();
        target
    }
    pub(crate) fn defer(&mut self, delay: u64, message: Value, push: bool) {
        self.pending.push(Pending {
            due: self.now_ms.saturating_add(delay),
            target: self.target(),
            message,
            push,
        });
    }
    /// Simulated response delay in milliseconds.
    pub fn latency_ms(&self) -> u64 {
        self.latency
    }
    /// Is this request ID awaiting a reply to this window?
    pub fn is_pending(&self, id: &str) -> bool {
        self.pending
            .iter()
            .any(|p| p.window_id() == self.window_id && p.message["id"] == id)
    }
    /// Cancel only this caller's delayed response with the matching correlation ID.
    pub fn cancel_pending(&mut self, id: &str) -> bool {
        let before = self.pending.len();
        self.cancel_matching(|message| message["id"] == id);
        self.pending.len() != before
    }
    pub(crate) fn cancel_matching(&mut self, mut filter: impl FnMut(&Value) -> bool) {
        self.pending
            .retain(|p| p.window_id() != self.window_id || !filter(&p.message));
    }
    /// Authentication and eligibility checks are owned by this runtime context.
    pub fn runtime(&self) -> Option<ServiceRuntimeContext> {
        self.mailbox.lock().runtime.clone()
    }
}

pub(crate) struct Engine {
    domain: String,
    definition: MockServiceDefinition,
    calls: usize,
    pub options: MockOptions,
    pub data: Value,
    pub store: MockNostrStore,
    owns_store: bool,
    pub rng: SeededRng,
    pub now_ms: u64,
    pub listeners: BTreeMap<(String, String), EventListener>,
    pub pending: Vec<Pending>,
    pub mailbox: Mailbox,
}

impl Engine {
    fn dispatch(
        &mut self,
        window_id: &str,
        message: &Value,
        route: &str,
        approval: Option<&ApprovalSignal>,
    ) -> Vec<Value> {
        // Match web conformance's backend.calls proxy at handler entry,
        // before route matching, reply generation or delayed delivery.
        self.calls = self.calls.saturating_add(1);
        let Some(&handler) = self.definition.routes.get(route) else {
            return vec![];
        };
        let local_start = {
            let mut mailbox = self.mailbox.lock();
            mailbox.windows.insert(window_id.into());
            (!self.domain.is_empty() && mailbox.runtime.is_none()).then_some(mailbox.sent.len())
        };
        let mut context = MockRouteContext {
            window_id,
            message,
            route,
            options: &self.options,
            now_ms: self.now_ms,
            rng: &mut self.rng,
            store: &self.store,
            mailbox: &self.mailbox,
            listeners: &mut self.listeners,
            pending: &mut self.pending,
            approval,
            latency: self.options.latency_ms,
            output: vec![],
        };
        handler(&mut context, &mut self.data);
        // The standalone web mock remembers the caller's sink. A push to this
        // window during the handler runs through that same sink, interleaved
        // with ordinary replies. Attached hosts route pushes independently.
        if let Some(start) = local_start {
            let mailbox = self.mailbox.lock();
            let sent = &mailbox.sent[start..];
            if sent.len() != context.output.len() {
                return sent
                    .iter()
                    .filter(|e| e.window_id == window_id)
                    .map(|e| e.message.clone())
                    .collect();
            }
        }
        context.output
    }
    pub(crate) fn cancel_pending(&mut self, window_id: &str) {
        self.pending.retain(|item| item.window_id() != window_id);
    }
    pub(crate) fn destroy(&mut self, window_id: &str) {
        self.listeners.retain(|(w, _), _| w != window_id);
        self.cancel_pending(window_id);
        self.mailbox.lock().windows.remove(window_id);
        domains::destroy(&self.domain.clone(), self, window_id);
    }
}

/// Cloneable host handler. Clones refer to the same controls and domain state.
#[derive(Clone)]
pub struct MockService {
    /// Inspect live data, deliveries and timers.
    pub mock: MockControls,
    descriptor: ServiceDescriptor,
    relay_approval: Option<ApprovalSignal>,
    built_in: bool,
    requests: MessageCapabilities,
    pushes: MessageCapabilities,
}

impl MockService {
    /// Dispatch synchronously in a test. Registered hosts use `Runtime` for policy and identity checks.
    pub fn dispatch(&self, window_id: &str, message: &Value) -> Vec<Value> {
        let route = text(&message["type"]);
        self.mock
            .lock()
            .dispatch(window_id, message, route, self.relay_approval.as_ref())
    }
    pub(crate) fn domain(&self) -> &str {
        if self.built_in {
            &self.descriptor.name
        } else {
            ""
        }
    }
}

/// Send a declared push through the host's recipient policy or a standalone mock sink.
pub fn push_to_window(service: &MockService, window_id: &str, message: Value) -> bool {
    service.mock.lock().mailbox.push(window_id, message)
}

/// Record and immediately deliver a request-specific reply through a borrowed callback.
pub fn push_through(
    service: &MockService,
    window_id: &str,
    message: Value,
    send: &mut dyn FnMut(Value),
) {
    service
        .mock
        .lock()
        .mailbox
        .record(window_id, message.clone());
    send(message);
}

impl ServiceHandler for MockService {
    fn descriptor(&self) -> ServiceDescriptor {
        self.descriptor.clone()
    }
    fn message_capabilities(&self) -> MessageCapabilities {
        self.requests.clone()
    }
    fn push_capabilities(&self) -> MessageCapabilities {
        self.pushes.clone()
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        let mut engine = self.mock.lock();
        engine.mailbox.lock().runtime = Some(context.clone());
        if let Some(registered) = engine.definition.on_registered {
            registered(&context, &mut engine.data);
        }
    }
    fn on_unregistered(&mut self) {
        let mut e = self.mock.lock();
        if let Some(unregistered) = e.definition.on_unregistered {
            unregistered(&mut e.data);
        }
        let windows = e.mailbox.lock().windows.clone();
        for window in windows {
            e.destroy(&window);
        }
        e.mailbox.lock().runtime = None;
    }
    fn on_window_destroyed(&mut self, window_id: &str) {
        let mut engine = self.mock.lock();
        engine.destroy(window_id);
        if let Some(destroyed) = engine.definition.on_window_destroyed {
            destroyed(window_id, &mut engine.data);
        }
    }
    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        let mut e = self.mock.lock();
        if let Some(revoked) = e.definition.on_capability_revoked {
            revoked(window_id, capability, &mut e.data);
        } else {
            domains::revoke(&e.domain.clone(), &mut e, window_id, capability);
        }
    }
    fn on_permission_revoked(&mut self, window_id: &str) {
        if matches!(
            self.domain(),
            "webrtc" | "pow" | "torrent" | "soulseek" | "worker"
        ) {
            self.on_capability_revoked(window_id, None);
        } else {
            self.on_window_destroyed(window_id);
        }
    }
    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        for reply in self.dispatch(window_id, message) {
            send(reply);
        }
    }
    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        (self.domain() == "relay").then_some(self)
    }
}

impl RelayPlanningServiceHandler for MockService {
    fn plan_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
    ) -> Result<RelayOperationPlan, String> {
        let route = text(&message["type"]);
        match route.strip_prefix("relay.") {
            Some(op @ ("subscribe" | "query" | "publish" | "publishEncrypted"))
                if self.domain() == "relay" =>
            {
                Ok(RelayOperationPlan {
                    operation: op.into(),
                    relay_urls: vec![],
                    local_only: true,
                })
            }
            _ => Err(format!("relay mock cannot plan {route}")),
        }
    }

    fn execute_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        // The runtime collects a query through a subscription and forwards
        // an encrypted event as a signed publish. Both retain the original plan.
        if self.domain() != "relay"
            || !matches!(
                (plan.operation.as_str(), text(&message["type"])),
                ("subscribe" | "query", "relay.subscribe")
                    | ("query", "relay.query")
                    | ("publish" | "publishEncrypted", "relay.publish")
                    | ("publishEncrypted", "relay.publishEncrypted")
            )
        {
            return;
        }
        // Bind only this invocation. Other handles share the store but must
        // never inherit a caller's approval or cancellation.
        let mut execution = Self {
            relay_approval: Some(signal.clone()),
            ..self.clone()
        };
        execute_local_relay_operation(&mut execution, window_id, message, plan, signal, send);
    }
}
