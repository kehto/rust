//! Runtime ownership, session retirement and service attachment.

use crate::{
    ALL_CAPABILITIES, AclPersistence, AclStateContainer, DefaultPolicy, EnforceResult,
    FirewallObserver, FocusContextProvider, Identity, IncRuntime, LegacyFirewallAdapter,
    ManifestCache, ManifestPersistence, PermissionAdmission, PermissionPrincipal, RelayHandler,
    RuntimePermissions, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext, SessionEntry,
    SessionRegistry, SessionToken, StatePersistence, UnrecognizedTypeDiagnostic,
    legacy::LegacyGate, service::ServicePolicy,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

/// A message queued for one particular document. Recheck [`Runtime::is_current`]
/// immediately before crossing an asynchronous transport boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Delivery {
    /// Host transport address.
    pub window_id: String,
    /// Opaque registration identity, retained on the trusted side.
    pub token: SessionToken,
    /// Only this field goes on the NAP port.
    pub message: Value,
}

impl Delivery {
    pub(crate) fn new(token: &SessionToken, message: Value) -> Self {
        Self {
            window_id: token.window_id().into(),
            token: token.clone(),
            message,
        }
    }
}

/// One handler per exact domain.
pub type ServiceRegistry = BTreeMap<String, Box<dyn ServiceHandler>>;

// Both names are documented service slots. Only one can own NAP-RELAY.
pub(crate) fn relay_service(services: &mut ServiceRegistry) -> crate::RelayService<'_> {
    let name = if services.contains_key("relay") {
        "relay"
    } else {
        "relay-pool"
    };
    services.get_mut(name).map(Box::as_mut)
}

pub(crate) fn wire_domain(service: &str) -> &str {
    if service == "relay-pool" {
        "relay"
    } else {
        service
    }
}
/// Trusted diagnostics. Messages exclude raw applet payloads.
pub type WarningSink = Box<dyn FnMut(&str) + Send>;
/// Inspect a capability decision for a verified identity.
pub type AclObserver = Box<dyn FnMut(&Identity, &EnforceResult) + Send>;
/// Optional host query for the current signer's public identity and relay hints.
pub type IdentityProvider = Box<dyn FnMut(&str) -> (String, Value) + Send>;
/// Optional host keyboard receiver, called after source and grant checks.
pub type HotkeyAdapter = Box<dyn FnMut(&str, &Value) + Send>;

/// Host choices. No browser, webview, network executor or disk store is required.
/// The standalone default is permissive for known ACL capabilities, matching
/// the web runtime. Pin domains on every session and select
/// [`DefaultPolicy::Restrictive`] when hosting untrusted documents.
#[derive(Default)]
pub struct RuntimeAdapter {
    /// Initial handlers, copied into the runtime at construction.
    pub services: ServiceRegistry,
    /// Maximum implicit policy for unknown identities. A saved restrictive
    /// default stays restrictive even when this option is permissive.
    pub acl_default_policy: DefaultPolicy,
    /// Optional host policy record.
    pub acl_persistence: Option<Box<dyn AclPersistence>>,
    /// Optional catalog record.
    pub manifest_persistence: Option<Box<dyn ManifestPersistence>>,
    /// Scoped applet storage. Defaults to in-process [`crate::MemoryStorage`].
    pub state_persistence: Box<dyn StatePersistence>,
    /// Optional manager for document admission, operation prompts and time budgets.
    pub permissions: Option<RuntimePermissions>,
    /// Host-attested focus for temporal policies.
    pub get_focus_context: Option<FocusContextProvider>,
    /// Behavioral migration adapter for hosts without scoped approvals.
    pub legacy_firewall: Option<Box<dyn LegacyFirewallAdapter>>,
    /// Observe legacy blocks, questions and flags.
    pub on_firewall_event: Option<FirewallObserver>,
    /// Relay pool, signing, cache, time and event delivery configuration.
    pub relay: RelayHandler,
    /// Endpoint generator and channel router.
    pub inc: IncRuntime,
    /// Public identity query hook when no identity service is registered.
    pub identity: Option<IdentityProvider>,
    /// Receiver for authorized key forwarding.
    pub hotkeys: Option<HotkeyAdapter>,
    /// Capability-decision callback.
    pub on_acl_check: Option<AclObserver>,
    /// Host-only warning sink. Defaults to standard error.
    pub on_warning: Option<WarningSink>,
}

/// Owns the live registrations, authorization state and service lifetimes of one host.
pub struct Runtime {
    pub(crate) sessions: SessionRegistry,
    pub(crate) pending: BTreeMap<String, PermissionPrincipal>,
    pub(crate) admissions: BTreeMap<String, PermissionAdmission>,
    pub(crate) permissions: Option<Arc<Mutex<RuntimePermissions>>>,
    pub(crate) focus: Option<FocusContextProvider>,
    pub(crate) legacy: Option<LegacyGate>,
    pub(crate) services: ServiceRegistry,
    pub(crate) contexts: BTreeMap<String, ServiceRuntimeContext>,
    pub(crate) acl: AclStateContainer,
    /// Advisory catalog cache. Never used to grant a session.
    pub manifest_cache: ManifestCache,
    pub(crate) storage: Box<dyn StatePersistence>,
    pub(crate) relay: RelayHandler,
    pub(crate) counts: crate::count::CountQueries,
    pub(crate) inc: IncRuntime,
    pub(crate) outgoing: Vec<Delivery>,
    pub(crate) seen: BTreeMap<String, BTreeSet<(String, String)>>,
    pub(crate) identity: Option<IdentityProvider>,
    pub(crate) hotkeys: Option<HotkeyAdapter>,
    pub(crate) audit: Option<AclObserver>,
    pub(crate) warn: WarningSink,
    pub(crate) ignored: UnrecognizedTypeDiagnostic,
    pub(crate) unrouted: BTreeSet<String>,
    pub(crate) destroyed: bool,
}

/// Construct a transport-independent runtime with the supplied adapters.
///
/// ```
/// use kehto_runtime::{create_runtime, RuntimeAdapter, SessionEntry};
/// let mut runtime = create_runtime(RuntimeAdapter::default());
/// let token = runtime.register_session(SessionEntry::new("tab","feed","hash").with_domains(["theme"]));
/// let request = serde_json::json!({"type":"theme.get","id":"read"});
/// let messages = runtime.handle_bound_message(&token,&request);
/// assert_eq!(messages[0].message["type"], "theme.get.result");
/// runtime.destroy_bound_window(&token);
/// assert!(runtime.handle_bound_message(&token,&request).is_empty());
/// ```
pub fn create_runtime(adapter: RuntimeAdapter) -> Runtime {
    Runtime::new(adapter)
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new(RuntimeAdapter::default())
    }
}

impl Runtime {
    /// Load host snapshots and attach each initial service.
    pub fn new(adapter: RuntimeAdapter) -> Self {
        let mut warn = adapter
            .on_warning
            .unwrap_or_else(|| Box::new(|message| eprintln!("{message}")));
        let mut acl = AclStateContainer::new(adapter.acl_default_policy, adapter.acl_persistence);
        if acl.load().is_err() {
            warn("[KEHTO_ACL_LOAD] Cannot read ACL snapshot. Refusing implicit grants.");
            acl.restrict_on_load_failure();
        }
        let mut cache = ManifestCache::new(adapter.manifest_persistence);
        if cache.load().is_err() {
            warn("[KEHTO_MANIFEST_CACHE] Ignored unreadable manifest metadata.");
        }
        let legacy = LegacyGate::new(
            adapter.permissions.is_some(),
            adapter.legacy_firewall,
            adapter.on_firewall_event,
            &mut warn,
        );
        let mut runtime = Self {
            sessions: SessionRegistry::default(),
            pending: BTreeMap::new(),
            admissions: BTreeMap::new(),
            permissions: adapter.permissions.map(|p| Arc::new(Mutex::new(p))),
            focus: adapter.get_focus_context,
            legacy,
            services: BTreeMap::new(),
            contexts: BTreeMap::new(),
            acl,
            manifest_cache: cache,
            storage: adapter.state_persistence,
            relay: adapter.relay,
            counts: Default::default(),
            inc: adapter.inc,
            outgoing: Vec::new(),
            seen: BTreeMap::new(),
            identity: adapter.identity,
            hotkeys: adapter.hotkeys,
            audit: adapter.on_acl_check,
            warn,
            ignored: UnrecognizedTypeDiagnostic::default(),
            unrouted: BTreeSet::new(),
            destroyed: false,
        };
        for (domain, service) in adapter.services {
            runtime.attach(domain, service);
        }
        runtime
    }

    /// Once destroyed, this runtime refuses new registrations and dispatch.
    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    /// The host can inspect but cannot mutate the live registry behind the runtime.
    pub fn session_registry(&self) -> &SessionRegistry {
        &self.sessions
    }

    /// Attach a fresh verified source. With scoped permissions, use
    /// [`Self::prepare_admission_for`] and [`Self::register_admitted_session`] to prompt
    /// before running the document. Failed registrations return an inactive token.
    pub fn register_session(&mut self, entry: SessionEntry) -> SessionToken {
        let id = &entry.window_id;
        self.destroy_window(id);
        self.pending.remove(id);
        if self.destroyed {
            return SessionToken::inactive(id);
        }
        if let Some(policy) = &self.permissions {
            let Ok(mut policy) = policy.lock() else {
                return SessionToken::inactive(id);
            };
            policy.retire(id);
            let Some(principal) = entry.permission_principal.clone() else {
                return SessionToken::inactive(id);
            };
            if policy
                .register(id, principal, &entry.aggregate_hash)
                .is_err()
            {
                return SessionToken::inactive(id);
            }
        }
        self.bind(entry)
    }

    pub(crate) fn bind(&mut self, entry: SessionEntry) -> SessionToken {
        if let Some(adapter) = self.legacy_firewall() {
            adapter.reset_init_budget(&entry.window_id);
        }
        self.relay.register_pubkey(&entry.window_id, &entry.pubkey);
        let token = self.sessions.register(entry);
        self.refresh_window(token.window_id());
        token
    }

    /// Invalidate a registration only if this token still owns the window,
    /// even when the owner has already lost its permissions.
    pub fn destroy_bound_window(&mut self, token: &SessionToken) -> bool {
        if !self.sessions.is_current(token) {
            return false;
        }
        self.destroy_window(token.window_id());
        true
    }

    /// Retire the document and all services, subscriptions and channels bound to it.
    /// Calling this twice notifies each registered service only once.
    pub fn destroy_window(&mut self, window_id: &str) {
        if self.sessions.unregister(window_id).is_none() {
            return;
        }
        self.admissions.remove(window_id);
        self.seen.remove(window_id);
        self.outgoing
            .retain(|delivery| delivery.window_id != window_id);
        for context in self.contexts.values() {
            context.retire_window(window_id);
        }
        if let Some(manager) = &self.permissions {
            policy_guard(manager).retire(window_id);
        }
        self.relay.destroy_window(window_id);
        self.counts.retire(window_id);
        let terminal = self.inc.retire_endpoint(window_id);
        self.queue(terminal);
        notify_service_window_destroyed(&mut self.services, window_id);
    }

    /// Unregister a transport and release its per-document resources.
    pub fn unregister_session(&mut self, window_id: &str) {
        self.destroy_window(window_id);
    }

    /// Opaque NAP-INC address for one live, exposed registration.
    pub fn get_inc_endpoint_id(&mut self, window_id: &str) -> Option<String> {
        if !self.can_access(window_id, "inc") {
            return None;
        }
        self.inc.endpoint_id(window_id, &self.sessions)
    }

    /// Attach or replace a local, worker-backed or mock service.
    pub fn register_service(
        &mut self,
        name: impl Into<String>,
        handler: impl ServiceHandler + 'static,
    ) {
        self.attach(name.into(), Box::new(handler));
    }

    fn attach(&mut self, name: String, handler: Box<dyn ServiceHandler>) {
        if self.destroyed {
            return;
        }
        self.deactivate(&name);
        if name == "relay" {
            self.deactivate("relay-pool");
        }
        self.services.insert(name.clone(), handler);
        if name != "relay-pool" || !self.has_service("relay") {
            self.activate(&name);
        }
    }

    fn activate(&mut self, name: &str) {
        let policy = self
            .permissions
            .as_ref()
            .map(|p| p.clone() as Arc<dyn ServicePolicy>);
        let context = ServiceRuntimeContext::new(
            policy,
            self.services[name].push_capabilities(),
            wire_domain(name),
        );
        for entry in self.sessions.get_all_entries() {
            self.update_context(&context, entry);
        }
        let attached = self.services.get_mut(name).is_some_and(|handler| {
            catch_unwind(AssertUnwindSafe(|| handler.on_registered(context.clone()))).is_ok()
        });
        if !attached {
            context.detach();
            self.unregister_service(name);
            (self.warn)(
                "[KEHTO_SERVICE_ATTACH] Failed to initialize a service. Its registration was removed.",
            );
            return;
        }
        self.contexts.insert(name.into(), context);
    }

    /// Retire an attachment and discard any pending replies from it.
    /// When both relay providers are installed, removing `relay` activates
    /// `relay-pool` with a fresh context and no surviving subscriptions.
    pub fn unregister_service(&mut self, name: &str) {
        self.deactivate(name);
        if self.services.remove(name).is_some()
            && name == "relay"
            && self.has_service("relay-pool")
            && !self.destroyed
        {
            self.activate("relay-pool");
        }
    }

    fn deactivate(&mut self, name: &str) {
        if let Some(context) = self.contexts.remove(name)
            && let Some(handler) = self.services.get_mut(name)
        {
            context.detach();
            if wire_domain(name) == "relay" {
                self.relay.reset_service();
            } else if name == "count" {
                self.counts = Default::default();
            }
            let _ = catch_unwind(AssertUnwindSafe(|| handler.on_unregistered()));
        }
    }

    /// Check the exact registration key. Metadata alone does not grant a domain.
    pub fn has_service(&self, name: &str) -> bool {
        self.services.contains_key(name)
    }

    /// Snapshot of registered domain names in deterministic order.
    pub fn list_services(&self) -> Vec<String> {
        self.services.keys().cloned().collect()
    }

    /// Inspect service metadata without exposing the handler itself.
    pub fn service_descriptor(&self, name: &str) -> Option<ServiceDescriptor> {
        self.services.get(name).map(|service| service.descriptor())
    }

    pub(crate) fn capabilities(&self, identity: &Identity) -> BTreeSet<String> {
        ALL_CAPABILITIES
            .iter()
            .filter(|cap| self.acl.check(identity, cap))
            .map(|cap| (*cap).to_owned())
            .collect()
    }

    fn update_context(&self, context: &ServiceRuntimeContext, entry: &SessionEntry) {
        if self.acl.is_blocked(&entry.identity()) {
            context.retire_window(&entry.window_id);
        } else if let Some(token) = self.sessions.token(&entry.window_id) {
            context.update_window(
                entry,
                &token,
                self.capabilities(&entry.identity()),
                entry.domains.clone(),
            );
        }
    }

    pub(crate) fn refresh_window(&self, window_id: &str) {
        self.sessions
            .get_entry_by_window_id(window_id)
            .into_iter()
            .for_each(|entry| {
                for context in self.contexts.values() {
                    self.update_context(context, entry);
                }
            });
    }

    pub(crate) fn queue(&mut self, results: Vec<(String, Value)>) {
        for (window_id, message) in results {
            if let Some(token) = self.sessions.token(&window_id) {
                self.outgoing.push(Delivery::new(&token, message));
            }
        }
    }

    /// Persist snapshots and permanently retire all registrations.
    pub fn destroy(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        while let Some(window) = self
            .sessions
            .get_all_entries()
            .first()
            .map(|s| s.window_id.clone())
        {
            self.destroy_window(&window);
        }
        for name in self.list_services() {
            self.unregister_service(&name);
        }
        if let Some(manager) = &self.permissions {
            policy_guard(manager).destroy();
        }
        self.pending.clear();
        self.relay.clear();
        self.inc.clear();
        self.outgoing.clear();
        let _ = self.manifest_cache.persist();
        self.acl.persist();
        if let Some(gate) = &mut self.legacy {
            gate.adapter.persist();
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// Deliver a per-registration cleanup callback to each service. One failed
/// cleanup cannot keep other services' windows alive.
pub fn notify_service_window_destroyed(services: &mut ServiceRegistry, window_id: &str) {
    for service in services.values_mut() {
        let _ = catch_unwind(AssertUnwindSafe(|| service.on_window_destroyed(window_id)));
    }
}

// Cleanup is allowed after a poisoned lock. Admission always checks the lock
// result explicitly and will never turn a failed lock into a permissive policy.
pub(crate) fn policy_guard(
    manager: &Mutex<RuntimePermissions>,
) -> std::sync::MutexGuard<'_, RuntimePermissions> {
    manager
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
