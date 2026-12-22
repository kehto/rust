use kehto_runtime::{MemoryStorage, StatePersistence};

/// Allocate isolated in-memory storage. The runtime scopes every key before calling it.
pub fn create_mock_state_persistence() -> MemoryStorage {
    MemoryStorage::default()
}

use crate::{
    MOCK_EPOCH_SECONDS, MOCK_NAP_REGISTRY, MOCK_STORE_EVENTS, MockDomainEntry, MockNostrStore,
    MockService, domains, handler, mock_shell_environment_domains,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Transform an outgoing serial frame into its loopback response.
pub type MockSerialEcho = fn(&[u8]) -> Vec<u8>;

/// Shared seed and service selection options.
///
/// ```
/// use kehto_mocks::{MockOptions, create_mock_nap_environment};
/// let options = MockOptions::default().with_domains(["relay", "identity"]).with_seed(7);
/// let env = create_mock_nap_environment(options);
/// assert_eq!(env.service_domains, ["identity", "relay"]);
/// ```
#[derive(Clone)]
pub struct MockOptions {
    /// Repeatable generator seed. The web default is 1.
    pub seed: u32,
    /// Initial clock time in milliseconds. Defaults to the web account fixture epoch.
    pub now_ms: u64,
    /// Delay responses until `mock.advance_by` reaches their deadline.
    pub latency_ms: u64,
    /// Restrict instantiation to these domains. An explicit empty list selects none.
    pub only: Option<Vec<String>>,
    /// Exclusions take precedence over `only`.
    pub except: Vec<String>,
    /// Account name or hex key. An empty string represents a signed-out user.
    pub user: Option<String>,
    /// Caller-supplied store. Resetting the environment preserves its contents.
    pub store: Option<MockNostrStore>,
    /// Optional deterministic transform for the serial loopback fixture.
    pub serial_echo: Option<MockSerialEcho>,
    /// Domain-specific fixture options, keyed by wire domain.
    pub overrides: BTreeMap<String, Value>,
}
impl Default for MockOptions {
    fn default() -> Self {
        Self {
            seed: 1,
            now_ms: MOCK_EPOCH_SECONDS * 1000,
            latency_ms: 0,
            only: None,
            except: vec![],
            user: None,
            store: None,
            serial_echo: None,
            overrides: BTreeMap::new(),
        }
    }
}
impl MockOptions {
    /// Restrict the set of requested service domains.
    pub fn with_domains(mut self, domains: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.only = Some(domains.into_iter().map(Into::into).collect());
        self
    }
    /// Choose a deterministic identifier stream.
    pub fn with_seed(mut self, seed: u32) -> Self {
        self.seed = seed;
        self
    }
    /// Choose the identity for the social domains.
    pub fn with_user(mut self, user: impl Into<String>) -> Self {
        self.user = Some(user.into());
        self
    }
    /// Set per-domain initialization options.
    pub fn with_override(mut self, domain: impl Into<String>, options: Value) -> Self {
        self.overrides.insert(domain.into(), options);
        self
    }
}

/// A registry of independent handlers plus runtime-owned domain names.
pub struct MockNapEnvironment {
    /// Handlers keyed by their bare wire domain. Clones retain the live controls.
    pub services: BTreeMap<String, MockService>,
    /// Domains to consider for an explicit host grant, including runtime-owned ones.
    pub domains: Vec<String>,
    /// Subset of domains served by a registered handler.
    pub service_domains: Vec<String>,
    /// Store shared by the social mocks.
    pub store: MockNostrStore,
    /// Clone this adapter into the runtime to share storage across reloads.
    pub state_persistence: MemoryStorage,
    owns_store: bool,
    now_ms: u64,
}

impl MockNapEnvironment {
    /// Attach shared service handles. The host chooses each session's grants and storage adapter.
    pub fn register(&self, runtime: &mut kehto_runtime::Runtime) {
        attach(&self.services, runtime);
    }

    /// Return the service only if it was selected and instantiated.
    pub fn get(&self, domain: &str) -> Option<&MockService> {
        self.services.get(domain)
    }
    /// Cancel pending work and restore all locally owned state.
    pub fn reset_all(&self) {
        reset_services(&self.services);
        self.state_persistence
            .clone()
            .clear("")
            .expect("in-memory storage");
        if self.owns_store {
            self.store.reset();
            self.store.set_time(self.now_ms);
        }
    }
}

/// Independent services, in registry order. Pass an explicit store to share events.
pub struct MockNapServices {
    /// Handlers keyed by bare wire domain.
    pub services: BTreeMap<String, MockService>,
    /// Selected services only. The runtime manages storage and INC.
    pub domains: Vec<String>,
}

impl MockNapServices {
    /// Return the selected handler by domain.
    pub fn get(&self, domain: &str) -> Option<&MockService> {
        self.services.get(domain)
    }
    /// Attach live controls to a runtime. Session grants remain a separate host decision.
    pub fn register(&self, runtime: &mut kehto_runtime::Runtime) {
        attach(&self.services, runtime);
    }
    /// Restore the selected fixtures and clear every delivery log.
    pub fn reset_all(&self) {
        reset_services(&self.services);
    }
}

fn attach(services: &BTreeMap<String, MockService>, runtime: &mut kehto_runtime::Runtime) {
    for (domain, service) in services {
        runtime.register_service(domain.clone(), service.clone());
    }
}

fn reset_services(services: &BTreeMap<String, MockService>) {
    for service in services.values() {
        service.mock.reset();
    }
}

impl MockDomainEntry {
    /// Build this service with its own controls. Host and adapter entries have no service.
    ///
    /// ```
    /// use kehto_mocks::{RELAY_MOCK_ENTRY, STORAGE_MOCK_ENTRY};
    /// let relay = RELAY_MOCK_ENTRY.create(Default::default()).unwrap();
    /// assert_eq!(relay.mock.routes(), RELAY_MOCK_ENTRY.routes);
    /// assert!(STORAGE_MOCK_ENTRY.create(Default::default()).is_none());
    /// ```
    pub fn create(&self, options: MockOptions) -> Option<MockService> {
        self.version.as_ref()?;
        let handler = domains::route_handler(&self.domain)?;
        Some(handler::built_in(self, options, handler))
    }
}

/// Instantiate selected registry entries independently. Use
/// [`create_mock_nap_environment`] for shared social state and storage.
pub fn create_mock_nap_services(
    entries: &[MockDomainEntry],
    options: MockOptions,
) -> MockNapServices {
    let mut services = BTreeMap::new();
    let mut domains = vec![];
    for entry in entries {
        let domain = &entry.domain;
        if options.except.contains(domain)
            || options
                .only
                .as_ref()
                .is_some_and(|only| !only.contains(domain))
            || services.contains_key(domain)
        {
            continue;
        }
        if let Some(service) = entry.create(options.clone()) {
            services.insert(domain.clone(), service);
            domains.push(domain.clone());
        }
    }
    MockNapServices { services, domains }
}

/// Construct a complete environment with a single shared event store.
pub fn create_mock_nap_environment(mut options: MockOptions) -> MockNapEnvironment {
    let owns_store = options.store.is_none();
    let now_ms = options.now_ms;
    let store = options
        .store
        .get_or_insert_with(|| MockNostrStore::new(MOCK_STORE_EVENTS.clone(), now_ms))
        .clone();
    if let Some(user) = &options.user {
        for domain in crate::MOCK_SOCIAL_DOMAINS {
            if let Some(fields) = options
                .overrides
                .get_mut(domain)
                .and_then(Value::as_object_mut)
            {
                fields.insert("user".into(), Value::String(user.clone()));
            }
        }
    }
    let selected = create_mock_nap_services(&MOCK_NAP_REGISTRY, options);
    let entries = MOCK_NAP_REGISTRY
        .iter()
        .filter(|row| selected.services.contains_key(&row.domain))
        .cloned()
        .collect::<Vec<_>>();
    MockNapEnvironment {
        domains: mock_shell_environment_domains(&entries),
        services: selected.services,
        service_domains: selected.domains,
        store,
        owns_store,
        now_ms,
        state_persistence: create_mock_state_persistence(),
    }
}

/// The storage quota cost in UTF-8 bytes, including multibyte characters.
pub fn utf8_byte_length(text: &str) -> usize {
    text.len()
}
