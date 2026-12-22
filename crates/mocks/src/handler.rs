//! Service handlers and test controls share one live simulation.

use crate::{
    EventListener, MockDomainEntry, MockDomainKind, MockNostrStore, MockOptions, SeededRng,
    create_seeded_rng, domains, store::text,
};
use kehto_runtime::{
    MessageCapabilities, RelayOperationPlan, ServiceDescriptor, ServiceEndpoint, ServiceHandler,
    ServiceRuntimeContext,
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
}

impl Target {
    pub(crate) fn send(&self, message: Value, push: bool) -> bool {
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
    pub(crate) fn deliver_reply(&self) {
        self.target.send(self.message.clone(), false);
    }
}

/// Exact inbound types map to functions over the service's JSON state.
pub type MockRoute = fn(&mut MockRouteContext<'_>, &mut Value);

/// Build a custom service without a provider or a runtime instance.
pub struct MockServiceDefinition {
    /// Host-defined wire domain.
    pub domain: String,
    /// Service descriptor version.
    pub version: String,
    /// Initial JSON state restored by reset.
    pub initial_state: Value,
    /// Exact inbound request types and their handlers.
    pub routes: BTreeMap<String, MockRoute>,
    /// Optional per-request capabilities for declared routes.
    pub capabilities: MessageCapabilities,
    /// Allowed unsolicited events and their recipient capabilities.
    pub pushes: MessageCapabilities,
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
        self.reply(json!({"error":error}));
    }
    /// Add a request-specific message to the reply stream.
    pub fn push(&mut self, message: Value) {
        if self.latency == 0 {
            self.mailbox.record(self.window_id, message.clone());
            self.output.push(message);
        } else {
            self.defer(self.latency, message, false);
        }
    }
    /// Deliver an asynchronous event after advancing the mock clock.
    pub fn after(&mut self, delay_ms: u64, message: Value) {
        self.defer(self.latency.saturating_add(delay_ms), message, true);
    }
    pub(crate) fn defer(&mut self, delay: u64, message: Value, push: bool) {
        self.pending.push(Pending {
            due: self.now_ms.saturating_add(delay),
            target: self.mailbox.target(self.window_id),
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
            .any(|p| p.target.window_id == self.window_id && p.message["id"] == id)
    }
    /// Cancel only this caller's delayed response with the matching correlation ID.
    pub fn cancel_pending(&mut self, id: &str) -> bool {
        let before = self.pending.len();
        self.cancel_matching(|message| message["id"] == id);
        self.pending.len() != before
    }
    pub(crate) fn cancel_matching(&mut self, mut filter: impl FnMut(&Value) -> bool) {
        self.pending
            .retain(|p| p.target.window_id != self.window_id || !filter(&p.message));
    }
    /// Authentication and eligibility checks are owned by this runtime context.
    pub fn runtime(&self) -> Option<ServiceRuntimeContext> {
        self.mailbox.lock().runtime.clone()
    }
}

pub(crate) struct Engine {
    domain: String,
    initial: Value,
    pub options: MockOptions,
    pub data: Value,
    pub store: MockNostrStore,
    owns_store: bool,
    pub rng: SeededRng,
    pub now_ms: u64,
    pub listeners: BTreeMap<(String, String), EventListener>,
    pub pending: Vec<Pending>,
    pub mailbox: Mailbox,
    custom: BTreeMap<String, MockRoute>,
}

impl Engine {
    fn dispatch(&mut self, window_id: &str, message: &Value, route: &str) -> Vec<Value> {
        let local_start = {
            let mut mailbox = self.mailbox.lock();
            mailbox.windows.insert(window_id.into());
            mailbox.runtime.is_none().then_some(mailbox.sent.len())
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
            latency: self.options.latency_ms,
            output: vec![],
        };
        if let Some(handler) = self.custom.get(route) {
            handler(&mut context, &mut self.data);
        } else {
            domains::dispatch(&self.domain, &mut context, &mut self.data);
        }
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
        self.pending
            .retain(|item| item.target.window_id != window_id);
    }
    pub(crate) fn destroy(&mut self, window_id: &str) {
        self.listeners.retain(|(w, _), _| w != window_id);
        self.cancel_pending(window_id);
        self.mailbox.lock().windows.remove(window_id);
        domains::destroy(&self.domain.clone(), self, window_id);
    }
}

/// Inspection and simulation controls shared by all clones of a service.
#[derive(Clone)]
pub struct MockControls {
    pub(crate) engine: Arc<Mutex<Engine>>,
    routes: Arc<Vec<String>>,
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
    /// All successful deliveries in order.
    pub fn sent(&self) -> Vec<MockSentEnvelope> {
        self.lock().mailbox.lock().sent.clone()
    }
    /// Runtime context, when attached through a service registry.
    pub fn runtime(&self) -> Option<ServiceRuntimeContext> {
        self.lock().mailbox.lock().runtime.clone()
    }
    /// Advance the simulation and deliver due messages in deadline order.
    pub fn advance_by(&self, ms: u64) -> Vec<MockSentEnvelope> {
        let mut e = self.lock();
        let previous = e.now_ms;
        e.now_ms = e.now_ms.saturating_add(ms);
        let now = e.now_ms;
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
        domains::advance_clock(&domain, &mut e, previous);
        e.mailbox.lock().sent[before..].to_vec()
    }
    /// Clear deliveries, subscriptions and scheduled work and restore the original seed.
    pub fn reset(&self) {
        let mut e = self.lock();
        e.data = e.initial.clone();
        e.listeners.clear();
        e.pending.clear();
        e.rng = create_seeded_rng(e.options.seed);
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

/// Cloneable host handler. Clones refer to the same controls and domain state.
#[derive(Clone)]
pub struct MockService {
    /// Inspect live data, deliveries and timers.
    pub mock: MockControls,
    descriptor: ServiceDescriptor,
    requests: MessageCapabilities,
    pushes: MessageCapabilities,
}

impl MockService {
    /// Dispatch synchronously in a test. Registered hosts use `Runtime` for policy and identity checks.
    pub fn dispatch(&self, window_id: &str, message: &Value) -> Vec<Value> {
        let route = text(&message["type"]);
        if !self.mock.routes().iter().any(|r| r == route) {
            return vec![];
        }
        self.mock.lock().dispatch(window_id, message, route)
    }
    pub(crate) fn domain(&self) -> &str {
        &self.descriptor.name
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
        self.mock.lock().mailbox.lock().runtime = Some(context);
    }
    fn on_unregistered(&mut self) {
        let mut e = self.mock.lock();
        let windows = e.mailbox.lock().windows.clone();
        for window in windows {
            e.destroy(&window);
        }
        e.mailbox.lock().runtime = None;
    }
    fn on_window_destroyed(&mut self, window_id: &str) {
        self.mock.lock().destroy(window_id);
    }
    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        let mut e = self.mock.lock();
        domains::revoke(&e.domain.clone(), &mut e, window_id, capability);
    }
    fn on_permission_revoked(&mut self, window_id: &str) {
        if self.domain() == "webrtc" {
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
    fn plan_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
    ) -> Option<Result<RelayOperationPlan, String>> {
        if self.domain() != "relay" {
            return None;
        }
        let route = text(&message["type"]);
        Some(match route.strip_prefix("relay.") {
            Some(op @ ("subscribe" | "query" | "publish" | "publishEncrypted")) => {
                Ok(RelayOperationPlan {
                    operation: op.into(),
                    relay_urls: vec![],
                    local_only: true,
                })
            }
            _ => Err(format!("relay mock cannot plan {route}")),
        })
    }
}

/// Define a custom domain over exact routes. Registration alone never grants access.
pub fn define_mock_service(definition: MockServiceDefinition, options: MockOptions) -> MockService {
    let routes = definition.routes.keys().cloned().collect();
    build(definition, options, routes, true)
}

pub(crate) fn built_in(entry: &MockDomainEntry, options: MockOptions) -> MockService {
    let mut options = options;
    if entry.domain == "pow" {
        options.seed = options.seed.wrapping_add(0x504f57);
    }
    let initial_state = domains::initial(&entry.domain, &options);
    let definition = MockServiceDefinition {
        domain: entry.domain.clone(),
        version: entry.version.clone().expect("mock factory"),
        initial_state,
        routes: BTreeMap::new(),
        capabilities: BTreeMap::new(),
        pushes: entry
            .pushes
            .iter()
            .map(|name| (name.clone(), None))
            .collect(),
    };
    build(
        definition,
        options,
        entry.routes.clone(),
        entry.kind == MockDomainKind::Extension,
    )
}

fn build(
    def: MockServiceDefinition,
    options: MockOptions,
    routes: Vec<String>,
    extension: bool,
) -> MockService {
    let requests = if extension {
        routes
            .iter()
            .map(|key| (key.clone(), def.capabilities.get(key).cloned().flatten()))
            .collect()
    } else {
        BTreeMap::new()
    };
    let owns_store = options.store.is_none();
    let store = options
        .store
        .clone()
        .unwrap_or_else(|| MockNostrStore::new(crate::MOCK_STORE_EVENTS.clone(), options.now_ms));
    let descriptor = ServiceDescriptor::new(&def.domain, def.version);
    let engine = Engine {
        domain: if def.routes.is_empty() {
            def.domain
        } else {
            String::new()
        },
        initial: def.initial_state.clone(),
        data: def.initial_state,
        store,
        owns_store,
        rng: create_seeded_rng(options.seed),
        now_ms: options.now_ms,
        options,
        pending: vec![],
        listeners: BTreeMap::new(),
        mailbox: Mailbox::default(),
        custom: def.routes,
    };
    let mock = MockControls {
        engine: Arc::new(Mutex::new(engine)),
        routes: Arc::new(routes),
    };
    MockService {
        mock,
        descriptor,
        requests,
        pushes: def.pushes,
    }
}
