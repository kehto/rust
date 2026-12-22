use super::types::*;
use indexmap::{IndexMap, IndexSet};
use kehto_nip::{ManifestFormat, NappletManifest};
use std::sync::{Arc, Mutex};

/// Convert an installed manifest to grouped intent contracts.
///
/// Call this with `verified_artifact.manifest()`. The function projects data,
/// it does not check the signature. NAP-INTENT requires current `z` and `i`
/// advertisements. Legacy combined declarations contribute no dispatch role.
pub fn manifest_to_intent_catalog_entry(
    manifest: &NappletManifest,
) -> Result<IntentCatalogEntry, IntentError> {
    let mut entry = IntentCatalogEntry {
        id: manifest.catalog_id.clone(),
        title: manifest.title.clone(),
        archetypes: IndexMap::new(),
    };
    if manifest.format == ManifestFormat::Legacy {
        return Ok(entry);
    }
    for role in &manifest.archetypes {
        if segments(&role.convention).map(|p| p.0) != Some(role.slug.as_str()) {
            return Err(IntentError::InvalidConvention);
        }
        let support = entry.archetypes.entry(role.slug.clone()).or_default();
        let contract = IntentContract {
            convention: role.convention.clone(),
            params: role.params.clone(),
        };
        // Two declarations can share a URI but advertise different parameters.
        // NAP-INTENT preserves each contract and deduplicates action/URI lists.
        if !support.contracts.contains(&contract) {
            support.contracts.push(contract);
        }
    }
    Ok(entry)
}

/// A listener receives a new snapshot when a catalog role or default changes.
pub type IntentChangeListener = Arc<dyn Fn(&IntentAvailability) + Send + Sync>;

/// Detach a catalog listener, releasing its runtime binding.
pub type IntentUnsubscribe = Box<dyn FnOnce() + Send>;

/// Host policy boundary between NAP-INTENT and the installed catalog.
pub trait IntentResolver: Send {
    /// Accept responsibility for delivery or return one pre-acceptance rejection.
    fn invoke(&self, request: &IntentRequest, context: &IntentResolverContext) -> IntentResult;
    /// Look up compatible installed handlers for a role.
    fn available(&self, archetype: &str) -> Result<IntentAvailability, IntentError>;
    /// List roles from installed manifest declarations.
    fn handlers(&self) -> Result<Vec<IntentAvailability>, IntentError>;
    /// Listen for user or catalog changes, if supported.
    fn on_changed(&self, _listener: IntentChangeListener) -> Option<IntentUnsubscribe> {
        None
    }
}

/// Choose from exact compatible handlers. None means the user cancelled.
pub type ChooseIntentHandler =
    dyn Fn(&str, &[IntentCandidate], &str) -> Option<String> + Send + Sync;
/// Authorize an explicit catalog identity for the authenticated sender.
pub type AuthorizeExplicitHandler = dyn Fn(&str, &str, &IntentRequest, &IntentCandidate, &IntentResolverContext) -> bool
    + Send
    + Sync;
/// Resolve a hint to a verified catalog ID subject to host discovery policy.
pub type ResolveHandlerHint =
    dyn Fn(&IntentHandlerHint, &[IntentCandidate]) -> Option<String> + Send + Sync;
/// Offer installation and return a catalog ID to check after reloading.
pub type OfferUninstalledHandlers =
    dyn Fn(&IntentRequest, &IntentResolverContext) -> Option<String> + Send + Sync;
/// Read the user's default for a single role.
pub type GetDefaultHandler = dyn Fn(&str) -> Option<String> + Send + Sync;

/// Host-owned installed catalog, target handoff and preference callbacks.
pub struct CatalogIntentResolverOptions {
    /// Read verified, policy-eligible installed entries in display order.
    pub load_catalog: Box<dyn Fn() -> Result<Vec<IntentCatalogEntry>, IntentError> + Send + Sync>,
    /// Retain the delivery by value before returning success. The controller
    /// starts the target and delivers after readiness, independently of the source.
    pub targets: Box<dyn Fn(IntentDispatchParams) -> Result<(), IntentError> + Send + Sync>,
    /// Read the user's applicable default.
    pub get_default_handler: Option<Box<GetDefaultHandler>>,
    /// Ask the user when multiple candidates remain or the caller requested choice.
    pub choose_handler: Option<Box<ChooseIntentHandler>>,
    /// Explicit selection fails closed without this callback.
    pub authorize_explicit_handler: Option<Box<AuthorizeExplicitHandler>>,
    /// Ignore untrusted recommendations unless a host policy resolves them.
    pub resolve_handler_hint: Option<Box<ResolveHandlerHint>>,
    /// Called only when no installed handler can fulfill an implicit request.
    pub offer_uninstalled_handlers: Option<Box<OfferUninstalledHandlers>>,
}

impl CatalogIntentResolverOptions {
    /// Create a resolver configuration with explicit selection and discovery disabled.
    pub fn new(
        load_catalog: impl Fn() -> Result<Vec<IntentCatalogEntry>, IntentError> + Send + Sync + 'static,
        targets: impl Fn(IntentDispatchParams) -> Result<(), IntentError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            load_catalog: Box::new(load_catalog),
            targets: Box::new(targets),
            get_default_handler: None,
            choose_handler: None,
            authorize_explicit_handler: None,
            resolve_handler_hint: None,
            offer_uninstalled_handlers: None,
        }
    }
}

/// Clone a handle before registering to notify the runtime of preference changes.
#[derive(Clone)]
pub struct CatalogIntentResolver {
    options: Arc<CatalogIntentResolverOptions>,
    listeners: Arc<Mutex<Vec<IntentChangeListener>>>,
}

/// Build a catalog resolver without coupling the host to a window manager.
///
/// ```
/// use kehto_services::{CatalogIntentResolverOptions, create_catalog_intent_resolver, IntentResolver};
/// let (queue, _targets) = std::sync::mpsc::channel();
/// let resolver = create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
///     || Ok(vec![]),
///     move |delivery| queue.send(delivery).map_err(|_| kehto_services::IntentError::Rejected),
/// ));
/// assert!(!resolver.available("profile").unwrap().available);
/// ```
pub fn create_catalog_intent_resolver(
    options: CatalogIntentResolverOptions,
) -> CatalogIntentResolver {
    CatalogIntentResolver {
        options: Arc::new(options),
        listeners: Arc::default(),
    }
}

fn candidate(
    entry: &IntentCatalogEntry,
    role: &str,
    default: Option<&str>,
) -> Option<IntentCandidate> {
    if matches!(entry.id.as_str(), "" | "choose" | "default") {
        return None;
    }
    let support = entry.archetypes.get(role)?;
    let mut actions = IndexSet::new();
    let mut conventions = IndexSet::new();
    let mut contracts = Vec::new();
    for contract in &support.contracts {
        if let Some((slug, action)) = segments(&contract.convention)
            && slug == role
        {
            actions.insert(action.to_string());
            conventions.insert(contract.convention.clone());
            contracts.push(contract.clone());
        }
    }
    if contracts.is_empty() {
        return None;
    }
    Some(IntentCandidate {
        id: entry.id.clone(),
        title: entry.title.clone(),
        contracts,
        actions: actions.into_iter().collect(),
        conventions: conventions.into_iter().collect(),
        is_default: default == Some(entry.id.as_str()),
    })
}

impl CatalogIntentResolver {
    /// Recompute availability and notify listeners without holding the registry lock.
    pub fn notify_changed(&self, archetype: &str) -> Result<(), IntentError> {
        let availability = self.available(archetype)?;
        let listeners = self
            .listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for callback in listeners {
            callback(&availability);
        }
        Ok(())
    }

    fn snapshot(&self, catalog: &[IntentCatalogEntry], role: &str) -> IntentAvailability {
        let default = self
            .options
            .get_default_handler
            .as_ref()
            .and_then(|get| get(role));
        let candidates: Vec<_> = catalog
            .iter()
            .filter_map(|entry| candidate(entry, role, default.as_deref()))
            .collect();
        IntentAvailability {
            archetype: role.into(),
            available: !candidates.is_empty(),
            has_default: candidates.iter().any(|c| c.is_default),
            candidates,
        }
    }

    fn offer(
        &self,
        request: &IntentRequest,
        context: &IntentResolverContext,
        failure: IntentError,
    ) -> Result<String, IntentError> {
        if request.explicit().is_some() || context.signal.aborted() {
            return Err(failure);
        }
        let id = self
            .options
            .offer_uninstalled_handlers
            .as_ref()
            .and_then(|offer| offer(request, context))
            .ok_or(failure)?;
        // An installation offer is only a lookup key. Re-read verified contracts.
        let installed = self.available(&request.archetype)?;
        installed
            .candidates
            .into_iter()
            .find(|c| c.id == id && c.conventions.contains(&request.convention))
            .map(|c| c.id)
            .ok_or(failure)
    }

    fn select(
        &self,
        request: &IntentRequest,
        context: &IntentResolverContext,
        candidates: &[IntentCandidate],
    ) -> Result<String, IntentError> {
        let policy = &self.options;
        if let Some(id) = request.explicit() {
            let item = candidates
                .iter()
                .find(|c| c.id == id)
                .ok_or(IntentError::Rejected)?;
            let authorized = policy
                .authorize_explicit_handler
                .as_ref()
                .is_some_and(|check| check(&context.sender, id, request, item, context));
            return authorized.then(|| id.into()).ok_or(IntentError::Rejected);
        }
        let choose = request.handler.as_deref() == Some("choose");
        if !choose {
            if let Some(selected) = candidates.iter().find(|c| c.is_default) {
                return Ok(selected.id.clone());
            }
            if let (Some(hint), Some(resolve)) =
                (&request.handler_hint, &policy.resolve_handler_hint)
                && let Some(id) = resolve(hint, candidates)
                && candidates.iter().any(|c| c.id == id)
            {
                return Ok(id);
            }
            if let [only] = candidates {
                return Ok(only.id.clone());
            }
        }
        let chooser = policy.choose_handler.as_ref().ok_or(if choose {
            IntentError::Cancelled
        } else {
            IntentError::Rejected
        })?;
        let id = chooser(&request.archetype, candidates, &context.sender)
            .ok_or(IntentError::Cancelled)?;
        candidates
            .iter()
            .any(|c| c.id == id)
            .then_some(id)
            .ok_or(IntentError::Rejected)
    }
}

impl IntentResolver for CatalogIntentResolver {
    fn available(&self, archetype: &str) -> Result<IntentAvailability, IntentError> {
        Ok(self.snapshot(&(self.options.load_catalog)()?, archetype))
    }

    fn handlers(&self) -> Result<Vec<IntentAvailability>, IntentError> {
        let catalog = (self.options.load_catalog)()?;
        let roles: IndexSet<_> = catalog
            .iter()
            .flat_map(|entry| entry.archetypes.keys())
            .collect();
        Ok(roles
            .into_iter()
            .map(|role| self.snapshot(&catalog, role))
            .collect())
    }

    fn invoke(&self, request: &IntentRequest, context: &IntentResolverContext) -> IntentResult {
        request.validate()?;
        if context.sender.is_empty() {
            return Err(IntentError::Rejected);
        }
        let available = self.available(&request.archetype)?;
        let compatible: Vec<_> = available
            .candidates
            .into_iter()
            .filter(|c| c.conventions.contains(&request.convention))
            .collect();
        let handler = if compatible.is_empty() {
            let failure = if available.available {
                IntentError::UnsupportedAction
            } else {
                IntentError::NoHandler
            };
            self.offer(request, context, failure)?
        } else {
            self.select(request, context, &compatible)?
        };
        if context.signal.aborted() {
            return Err(IntentError::Rejected);
        }
        (self.options.targets)(IntentDispatchParams {
            handler: handler.clone(),
            source_window_id: context.source_window_id.clone(),
            behavior: request.behavior.clone(),
            delivery: IntentDelivery {
                sender: context.sender.clone(),
                archetype: request.archetype.clone(),
                action: request.action.clone(),
                convention: request.convention.clone(),
                payload: request.payload.clone(),
            },
        })
        .map_err(|_| IntentError::Rejected)?;
        Ok(IntentAcceptance {
            handler,
            archetype: request.archetype.clone(),
            action: request.action.clone(),
            convention: request.convention.clone(),
        })
    }

    fn on_changed(&self, listener: IntentChangeListener) -> Option<IntentUnsubscribe> {
        let handlers = self.listeners.clone();
        handlers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(listener.clone());
        Some(Box::new(move || {
            handlers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|item| !Arc::ptr_eq(item, &listener));
        }))
    }
}
