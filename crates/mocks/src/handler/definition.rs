//! Compose a custom request handler or use a built-in domain factory.

use super::{Engine, Mailbox, MockControls, MockRouteContext, MockService};
use crate::{
    MockDomainEntry, MockDomainKind, MockNostrStore, MockOptions, SeededRng, create_seeded_rng,
    domains,
};
use kehto_runtime::{MessageCapabilities, ServiceDescriptor, ServiceRuntimeContext};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// Exact inbound types map to functions over the service's JSON state.
pub type MockRoute = fn(&mut MockRouteContext<'_>, &mut Value);

/// Build a fresh mock state at construction and reset. The first request
/// continues from the generator position consumed by this function.
pub type MockStateFactory = fn(&mut SeededRng, &MockOptions) -> Value;

/// React to a capability change. A missing capability means all grants.
pub type MockRevocationHook = fn(&str, Option<&str>, &mut Value);

/// Build a custom service without a provider or a runtime instance.
/// Hooks receive exclusive state access. Use that state directly instead of
/// synchronously calling controls on the same service.
///
/// ```
/// use kehto_mocks::{define_mock_service, MockServiceDefinition, MockRoute, MockRouteContext};
/// use serde_json::{Value, json};
/// use std::collections::BTreeMap;
///
/// fn ping(request: &mut MockRouteContext<'_>, state: &mut Value) {
///     state["caller"] = json!(request.window_id);
///     request.reply(json!({"ok": true}));
/// }
/// let service = define_mock_service(MockServiceDefinition {
///     domain: "echo".into(),
///     version: "1.0.0".into(),
///     routes: BTreeMap::from([("echo.ping".into(), ping as MockRoute)]),
///     ..Default::default()
/// }, Default::default());
/// let reply = service.dispatch("panel", &json!({"type": "echo.ping", "id": "p"}));
/// assert_eq!(reply[0], json!({"type": "echo.ping.result", "id": "p", "ok": true}));
/// ```
#[derive(Default)]
pub struct MockServiceDefinition {
    /// Host-defined wire domain.
    pub domain: String,
    /// Service descriptor version.
    pub version: String,
    /// Optional human-readable service description.
    pub description: Option<String>,
    /// Extension routes are declared automatically. Use [`MockDomainKind::Service`]
    /// when emulating a domain whose routing belongs to the runtime.
    pub kind: MockDomainKind,
    /// Initial JSON state restored by reset unless a state factory is supplied.
    pub initial_state: Value,
    /// Build seeded state from the factory options on construction and reset.
    pub state_factory: Option<MockStateFactory>,

    /// Called after the runtime attaches its context.
    pub on_registered: Option<fn(&ServiceRuntimeContext, &mut Value)>,
    /// Called when the host detaches this handler.
    pub on_unregistered: Option<fn(&mut Value)>,
    /// Clear state belonging to a destroyed owner.
    pub on_window_destroyed: Option<fn(&str, &mut Value)>,
    /// Respond to the host revoking a capability for a particular owner.
    pub on_capability_revoked: Option<MockRevocationHook>,
    /// Exact inbound request types and their handlers.
    pub routes: BTreeMap<String, MockRoute>,
    /// Optional per-request capabilities for declared routes.
    pub capabilities: MessageCapabilities,
    /// Allowed unsolicited events and their recipient capabilities.
    pub pushes: MessageCapabilities,
}

impl MockServiceDefinition {
    pub(super) fn initialize(&self, options: &MockOptions) -> (Value, SeededRng) {
        let mut rng = create_seeded_rng(options.seed);
        let state = match self.state_factory {
            Some(create) => create(&mut rng, options),
            None => self.initial_state.clone(),
        };
        (state, rng)
    }
}

/// Define a custom domain over exact routes. Registration alone never grants access.
pub fn define_mock_service(definition: MockServiceDefinition, options: MockOptions) -> MockService {
    let routes = definition.routes.keys().cloned().collect();
    build(definition, options, routes, None)
}

pub(crate) fn built_in(
    entry: &MockDomainEntry,
    options: MockOptions,
    handler: MockRoute,
) -> MockService {
    let mut options = options;
    if let Some(fields) = options.overrides.get(&entry.domain) {
        options.seed = fields["seed"]
            .as_u64()
            .map_or(options.seed, |seed| seed as u32);
        options.latency_ms = fields["latencyMs"].as_u64().unwrap_or(options.latency_ms);
        if let Some(user) = fields["user"].as_str() {
            options.user = Some(user.into());
        }
    }
    if entry.domain == "pow" {
        options.seed = options.seed.wrapping_add(0x504f57);
    }
    let initial_state = domains::initial(&entry.domain, &options);
    let definition = MockServiceDefinition {
        domain: entry.domain.clone(),
        version: entry.version.clone().expect("mock factory"),
        initial_state,
        description: entry.description.clone(),
        kind: entry.kind,
        routes: entry
            .routes
            .iter()
            .cloned()
            .map(|name| (name, handler))
            .collect(),
        pushes: entry
            .pushes
            .iter()
            .map(|name| (name.clone(), None))
            .collect(),
        ..Default::default()
    };
    build(definition, options, entry.routes.clone(), Some(entry))
}

fn build(
    mut def: MockServiceDefinition,
    options: MockOptions,
    routes: Vec<String>,
    entry: Option<&MockDomainEntry>,
) -> MockService {
    let requests = if def.kind == MockDomainKind::Extension {
        routes
            .iter()
            .map(|key| (key.clone(), def.capabilities.get(key).cloned().flatten()))
            .collect()
    } else {
        std::mem::take(&mut def.capabilities)
    };
    let owns_store = options.store.is_none();
    let store = options
        .store
        .clone()
        .unwrap_or_else(|| MockNostrStore::new(crate::MOCK_STORE_EVENTS.clone(), options.now_ms));
    let mut descriptor = ServiceDescriptor::new(&def.domain, std::mem::take(&mut def.version));
    descriptor.description = def.description.take();
    let pushes = std::mem::take(&mut def.pushes);
    let (data, rng) = def.initialize(&options);
    let engine = Engine {
        domain: entry.map(|e| e.domain.clone()).unwrap_or_default(),
        definition: def,
        calls: 0,
        data,
        store,
        owns_store,
        rng,
        now_ms: options.now_ms,
        options,
        pending: vec![],
        listeners: BTreeMap::new(),
        mailbox: Mailbox::default(),
    };
    let mock = MockControls {
        engine: Arc::new(Mutex::new(engine)),
        routes: Arc::new(routes),
    };
    MockService {
        mock,
        descriptor,
        relay_approval: None,
        built_in: entry.is_some(),
        requests,
        pushes,
    }
}
