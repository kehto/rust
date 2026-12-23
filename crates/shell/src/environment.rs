//! Build each document's immutable, least-privilege shell environment.

use crate::SUPPORTED_DOMAINS;
use kehto_nip::VerifiedArtifact;
use kehto_runtime::{Identity, PermissionPrincipal};
use serde::Serialize;
use std::panic::{AssertUnwindSafe, catch_unwind};

// Keep this order in sync with @kehto/shell's buildShellCapabilities.
const NATIVE: &[&str] = &[
    "shell", "relay", "identity", "storage", "inc", "theme", "keys", "media", "notify",
];
const SERVICE_ONLY: &[&str] = &[
    "outbox", "config", "resource", "cvm", "upload", "intent", "link", "common", "lists", "serial",
    "ble", "webrtc", "dm", "count", "fs", "gamepad", "flow",
];

/// Identity observed when preparing a verified document.
///
/// The ACL uses the signed name and hash. Storage and scoped permissions
/// additionally distinguish publishers, manifest kinds and snapshots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OriginIdentity {
    /// NIP-5D name, empty for snapshots and root manifests.
    pub d_tag: String,
    /// SHA-256 of the verified HTML before CSP or namespace injection.
    pub aggregate_hash: String,
    /// Verified catalog coordinate, including publisher or snapshot event id.
    pub manifest_key: String,
}

impl From<&VerifiedArtifact> for OriginIdentity {
    fn from(artifact: &VerifiedArtifact) -> Self {
        Self {
            d_tag: artifact.d_tag().into(),
            aggregate_hash: artifact.artifact_hash().into(),
            manifest_key: artifact.catalog_id().into(),
        }
    }
}

impl OriginIdentity {
    /// Source-bound ACL key.
    pub fn identity(&self) -> Identity {
        Identity::new(&self.d_tag, &self.aggregate_hash)
    }

    /// Scoped permission key used for pre-execution admission.
    pub fn principal(&self) -> PermissionPrincipal {
        PermissionPrincipal::Verified {
            manifest_key: self.manifest_key.clone(),
            artifact_hash: self.aggregate_hash.clone(),
        }
    }
}

/// Domain presence on one injected namespace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ShellCapabilities {
    /// Bare domain names in shell advertisement order.
    pub domains: Vec<String>,
}

impl ShellCapabilities {
    /// Equivalent to checking a property on the injected namespace.
    pub fn supports(&self, domain: &str) -> bool {
        self.domains.iter().any(|d| d == domain)
    }
}

/// Descriptive snapshot delivered in the first `shell.init`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ShellEnvironment {
    /// Exactly the domains injected into this document.
    pub capabilities: ShellCapabilities,
    /// Exposed services from the runtime's live routing table.
    pub services: Vec<String>,
}

impl ShellEnvironment {
    pub(crate) fn restrict(&mut self, grants: &[String]) {
        self.capabilities.domains.retain(|d| grants.contains(d));
        self.services
            .retain(|name| self.capabilities.supports(name));
    }
}

/// A host hook can narrow the available set for a verified creation identity.
pub type ResolveEnvironment =
    Box<dyn Fn(&OriginIdentity, &ShellEnvironment) -> ShellEnvironment + Send>;

/// Check whether a device or service backend is live or configured. The
/// argument is a bare domain name. A panicking probe returns false.
pub type DomainProbe = Box<dyn Fn(&str) -> bool + Send>;

fn probe(predicate: &Option<DomainProbe>, domain: &str) -> bool {
    predicate
        .as_ref()
        .is_none_or(|check| catch_unwind(AssertUnwindSafe(|| check(domain))).unwrap_or(false))
}

/// Host capability policy. The bridge rechecks availability and per-identity
/// limits after prompts, at mount, at handoff and when routing traffic. Keep
/// callbacks fast, nonblocking and free of side effects.
#[derive(Default)]
pub struct CapabilityHooks {
    /// Never expose these domains, even if a service is registered.
    pub disabled_domains: Vec<String>,
    /// Expose the operation but indicate in the host UI that setup is incomplete.
    pub unconfigured_domains: Vec<String>,
    /// Probe a live backend for each candidate domain. Return false to omit
    /// a missing relay pool, uploader, device adapter or other provider.
    pub is_available: Option<DomainProbe>,
    /// Probe setup state for host UI only. False still allows advertisement.
    pub is_configured: Option<DomainProbe>,
    /// Optional per-identity restrictions. Returning unknown names adds no authority.
    pub resolve_environment: Option<ResolveEnvironment>,
}

/// Host-facing setup state. Applets see only domain presence or absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellDomainState {
    /// The domain has a binding and an available backend.
    Supported,
    /// The host still needs configuration before an operation can succeed.
    Unconfigured,
    /// The domain is unavailable or disabled.
    Disabled,
}

/// Resolve capabilities from the host's runtime and available browser bindings.
///
/// This returns an upper bound. [`resolve_shell_environment`] further restricts
/// the result to one document's explicit grants.
///
/// ```
/// use kehto_shell::{CapabilityHooks, build_shell_capabilities};
/// let hooks = CapabilityHooks { disabled_domains: vec!["relay".into()], ..Default::default() };
/// let caps = build_shell_capabilities(&hooks, &["config".into()]);
/// assert!(caps.supports("config"));
/// assert!(!caps.supports("relay"));
/// ```
pub fn build_shell_capabilities(hooks: &CapabilityHooks, services: &[String]) -> ShellCapabilities {
    let routed = SERVICE_ONLY
        .iter()
        .filter(|name| services.iter().any(|s| s == **name));
    let domains = NATIVE
        .iter()
        .chain(routed)
        .copied()
        .filter(|name| SUPPORTED_DOMAINS.contains(name))
        .filter(|name| !hooks.disabled_domains.iter().any(|d| d == name))
        .filter(|name| probe(&hooks.is_available, name))
        .map(str::to_owned)
        .collect();
    ShellCapabilities { domains }
}

/// Describe a domain for the host's setup UI, without changing its advertisement.
pub fn get_shell_domain_state(
    hooks: &CapabilityHooks,
    services: &[String],
    domain: &str,
) -> ShellDomainState {
    if !build_shell_capabilities(hooks, services).supports(domain) {
        ShellDomainState::Disabled
    } else if hooks.unconfigured_domains.iter().any(|d| d == domain)
        || !probe(&hooks.is_configured, domain)
    {
        ShellDomainState::Unconfigured
    } else {
        ShellDomainState::Supported
    }
}

/// Intersect live capabilities, explicit grants and per-identity policy.
///
/// Service names are also restricted to granted domains. A permission callback
/// cannot restore a disabled domain or publish a missing service.
pub fn resolve_shell_environment(
    hooks: &CapabilityHooks,
    services: &[String],
    origin: &OriginIdentity,
    grants: &[String],
) -> ShellEnvironment {
    let mut available = ShellEnvironment {
        capabilities: build_shell_capabilities(hooks, services),
        services: services.to_vec(),
    };
    available.restrict(grants);
    if let Some(resolve) = &hooks.resolve_environment {
        let narrowed =
            catch_unwind(AssertUnwindSafe(|| resolve(origin, &available))).unwrap_or_default();
        available.restrict(&narrowed.capabilities.domains);
        available
            .services
            .retain(|name| narrowed.services.contains(name));
    }
    available
}
