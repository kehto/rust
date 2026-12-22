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
        for (domain, service) in &self.services {
            runtime.register_service(domain.clone(), service.clone());
        }
    }

    /// Return the service only if it was selected and instantiated.
    pub fn get(&self, domain: &str) -> Option<&MockService> {
        self.services.get(domain)
    }
    /// Cancel pending work and restore all locally owned state.
    pub fn reset_all(&self) {
        for service in self.services.values() {
            service.mock.reset();
        }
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

/// Build the selected service map from registry entries.
pub fn create_mock_nap_services(
    entries: &[MockDomainEntry],
    options: MockOptions,
) -> MockNapEnvironment {
    let owns_store = options.store.is_none();
    let store = options
        .store
        .clone()
        .unwrap_or_else(|| MockNostrStore::new(MOCK_STORE_EVENTS.clone(), options.now_ms));
    let mut services = BTreeMap::new();
    let mut selected = vec![];
    let mut service_domains = vec![];
    for entry in entries {
        let domain = &entry.domain;
        if entry.version.is_none()
            || options.except.contains(domain)
            || options
                .only
                .as_ref()
                .is_some_and(|only| !only.contains(domain))
            || !domains::supported(domain)
            || services.contains_key(domain)
        {
            continue;
        }
        let mut config = options.clone();
        config.store = Some(store.clone());
        if let Some(fields) = options.overrides.get(domain) {
            config.seed = fields["seed"].as_u64().map_or(config.seed, |v| v as u32);
            config.latency_ms = fields["latencyMs"].as_u64().unwrap_or(config.latency_ms);
        }
        services.insert(domain.clone(), handler::built_in(entry, config));
        selected.push(entry.clone());
        service_domains.push(domain.clone());
    }
    let domains = mock_shell_environment_domains(&selected);
    MockNapEnvironment {
        services,
        domains,
        service_domains,
        store,
        owns_store,
        now_ms: options.now_ms,
        state_persistence: create_mock_state_persistence(),
    }
}

/// Construct a complete environment with a single shared event store.
pub fn create_mock_nap_environment(options: MockOptions) -> MockNapEnvironment {
    create_mock_nap_services(&MOCK_NAP_REGISTRY, options)
}

/// The storage quota cost in UTF-8 bytes, including multibyte characters.
pub fn utf8_byte_length(text: &str) -> usize {
    text.len()
}
