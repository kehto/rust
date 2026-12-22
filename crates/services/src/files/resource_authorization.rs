use super::resource_types::{
    ResourceErrorCode, ResourceIdentity, ResourceInfoContext, ResourceServiceError,
};
use crate::{LegacyWarning, approval_failure, is_approval_denial, permissions_enabled};
use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ApprovalSignal, ServiceEndpoint, ServiceRuntimeContext};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use thiserror::Error;
use url::{Host, Url};

const LEGACY: &str = "[FW-RESOURCE-LEGACY-001] Configure RuntimeAdapter.permissions and a verified session permission principal. Resolver-only policy is deprecated. Warning once per service instance.";

/// Why a resolver cannot use a particular network destination.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ResourceAuthorizationError {
    /// Not an absolute network URL.
    #[error("invalid network destination")]
    InvalidDestination,
    /// Remote protocols outside the approved transport families are disallowed.
    #[error("resource network destination scheme is not supported")]
    UnsupportedScheme,
    /// The applet cannot supply credentials.
    #[error("resource network destination credentials are not allowed")]
    Credentials,
    /// The resolver must pin public addresses for every connection.
    #[error("resource network address blocked")]
    AddressBlocked,
    /// The host denied or could not approve this hop.
    #[error("resource network permission unavailable or denied")]
    Denied,
}

impl From<ResourceAuthorizationError> for ResourceServiceError {
    fn from(error: ResourceAuthorizationError) -> Self {
        Self::new(ResourceErrorCode::BlockedByPolicy, error.to_string())
    }
}

fn public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_multicast()
                && !ip.is_broadcast()
                && ip.octets()[0] != 0
                && !(ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
        }
        IpAddr::V6(ip) => {
            !ip.is_loopback()
                && !ip.is_unicast_link_local()
                && !ip.is_unique_local()
                && !ip.is_multicast()
                && !ip.is_unspecified()
        }
    }
}

fn origin(destination: &str, addresses: &[IpAddr]) -> Result<String, ResourceAuthorizationError> {
    use ResourceAuthorizationError::*;
    let url = Url::parse(destination).map_err(|_| InvalidDestination)?;
    if !matches!(url.scheme(), "https" | "http" | "ws" | "wss") {
        return Err(UnsupportedScheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Credentials);
    }
    let literal = match url.host() {
        Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
        _ => None,
    };
    if addresses.is_empty()
        || !addresses.iter().copied().all(public_ip)
        || literal.is_some_and(|ip| addresses.iter().any(|address| *address != ip))
    {
        return Err(AddressBlocked);
    }
    Ok(url.origin().ascii_serialization())
}

/// Resource URL and all actual destinations share a single cancellation boundary.
#[derive(Clone)]
pub(super) struct ResourceCaller {
    pub info: ResourceInfoContext,
    pub signal: ApprovalSignal,
    runtime: Option<ServiceRuntimeContext>,
    endpoint: Option<ServiceEndpoint>,
    warning: Arc<Mutex<LegacyWarning>>,
}

impl ResourceCaller {
    pub fn new(
        window: &str,
        runtime: Option<&ServiceRuntimeContext>,
        warning: Arc<Mutex<LegacyWarning>>,
        signal: ApprovalSignal,
    ) -> Self {
        let identity = runtime.and_then(|context| {
            Some(ResourceIdentity {
                manifest_key: context.resolve_manifest_key(window)?,
                artifact_hash: context.resolve_artifact_hash(window)?,
            })
        });
        Self {
            info: ResourceInfoContext {
                window_id: window.into(),
                identity,
            },
            signal,
            endpoint: runtime.and_then(|context| context.endpoint(window)),
            runtime: runtime.cloned(),
            warning,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.signal.aborted()
            || (self.runtime.is_some()
                && !self
                    .endpoint
                    .as_ref()
                    .is_some_and(ServiceEndpoint::is_current))
    }

    pub fn begin(&self, url: &str) -> Result<ResourceFetchInit, ResourceServiceError> {
        if self.cancelled() {
            return Err(ResourceAuthorizationError::Denied.into());
        }
        let approval = if let Some(context) = self
            .runtime
            .as_ref()
            .filter(|c| permissions_enabled(Some(c)))
        {
            context
                .authorize_with_signal(
                    &self.info.window_id,
                    "resource.bytes",
                    &[crate::approval::resource("resource", "resource.bytes", url)],
                )
                .map_err(|failure| {
                    // NAP-RESOURCE #80 has no capacity error. Keep web's distinction
                    // between host unavailability and an actual policy denial.
                    if is_approval_denial(failure) {
                        ResourceServiceError::new(
                            ResourceErrorCode::BlockedByPolicy,
                            "resource permission unavailable or denied",
                        )
                    } else {
                        ResourceServiceError::new(
                            ResourceErrorCode::NetworkError,
                            approval_failure(failure, "resource permission denied"),
                        )
                    }
                })?
        } else {
            self.warning
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .warn_once(LEGACY);
            ApprovalSignal::default()
        };
        Ok(ResourceFetchInit {
            caller: self.clone(),
            approval,
            origins: BTreeMap::new(),
        })
    }
}

/// Network gate passed to the resolver. Every hop must be approved after DNS
/// resolution. The host connects to a checked IP without resolving the name a
/// second time, disables automatic redirects and validates TLS for the hostname.
pub trait AuthorizeNetwork {
    /// Validate public addresses and obtain origin approval. A same-origin
    /// redirect reuses the active grant but always repeats the address checks.
    fn authorize_network(
        &mut self,
        destination: &str,
        addresses: &[IpAddr],
    ) -> Result<(), ResourceAuthorizationError>;
}

/// Request-scoped context with an authenticated window and active approvals.
/// Never retain this across fetches or share results between different identities.
pub struct ResourceFetchInit {
    caller: ResourceCaller,
    approval: ApprovalSignal,
    origins: BTreeMap<String, ApprovalSignal>,
}

impl ResourceFetchInit {
    /// Method allowed by this read-only interface.
    pub fn method(&self) -> &'static str {
        "GET"
    }

    /// The authenticated caller, never read from the URL or payload.
    pub fn window_id(&self) -> &str {
        &self.caller.info.window_id
    }

    /// Verified manifest and artifact cache key, when available.
    pub fn identity(&self) -> Option<&ResourceIdentity> {
        self.caller.info.identity.as_ref()
    }

    /// Request cancellation signal for the host's network adapter.
    pub fn signal(&self) -> &ApprovalSignal {
        &self.caller.signal
    }

    /// Check before every side effect and after waiting for a network read.
    pub fn cancelled(&self) -> bool {
        self.caller.cancelled()
            || self.approval.aborted()
            || self.origins.values().any(ApprovalSignal::aborted)
    }
}

impl AuthorizeNetwork for ResourceFetchInit {
    fn authorize_network(
        &mut self,
        destination: &str,
        addresses: &[IpAddr],
    ) -> Result<(), ResourceAuthorizationError> {
        let key = origin(destination, addresses)?;
        if self.cancelled() {
            return Err(ResourceAuthorizationError::Denied);
        }
        if self.origins.contains_key(&key) {
            return Ok(());
        }
        let signal = if let Some(context) = &self.caller.runtime {
            let requirement = PermissionRequirement {
                category: PermissionCategory::Network,
                domain: "resource".into(),
                operation: "resource.network".into(),
                scope: PermissionScope::origin(&key),
            };
            context
                .authorize_with_signal(self.window_id(), "resource.network", &[requirement])
                .map_err(|_| ResourceAuthorizationError::Denied)?
        } else {
            ApprovalSignal::default()
        };
        self.origins.insert(key, signal);
        Ok(())
    }
}
