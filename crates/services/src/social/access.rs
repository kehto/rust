use crate::{approval::resource, approval_failure, parse_relay_url, permissions_enabled};
use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ApprovalSignal, ServiceRuntimeContext};

/// The host can inspect this context during a COMMON or LISTS operation.
/// Check the signal before each delayed side effect.
pub struct SocialServiceContext<'a> {
    /// Authenticated requester.
    pub window_id: &'a str,
    /// Exact host-planned destinations. Absent for local and host-only operations.
    pub relays: Option<&'a [String]>,
    /// Revoked with the grant or window.
    pub signal: ApprovalSignal,
}

impl<'a> SocialServiceContext<'a> {
    pub(super) fn host_only(window_id: &'a str) -> Self {
        Self {
            window_id,
            relays: None,
            signal: Default::default(),
        }
    }

    pub(super) fn local(
        runtime: Option<&ServiceRuntimeContext>,
        window_id: &'a str,
        domain: &str,
        operation: &str,
    ) -> Result<Self, &'static str> {
        if let Some(runtime) = runtime.filter(|r| permissions_enabled(Some(r))) {
            Self::authorized(runtime, window_id, domain, operation, &[], None)
        } else {
            Ok(Self::host_only(window_id))
        }
    }

    pub(super) fn authorized(
        runtime: &ServiceRuntimeContext,
        window_id: &'a str,
        domain: &str,
        operation: &str,
        resources: &[&str],
        relays: Option<&'a [String]>,
    ) -> Result<Self, &'static str> {
        let mut requirements = vec![PermissionRequirement::interface(domain)];
        requirements.extend(resources.iter().map(|key| resource(domain, operation, key)));
        for relay in relays.unwrap_or_default() {
            requirements.push(network(domain, operation, relay).ok_or("forbidden")?);
        }
        let signal = runtime
            .authorize_with_signal(window_id, operation, &requirements)
            .map_err(|status| approval_failure(status, "user-denied"))?;
        Ok(Self {
            window_id,
            relays,
            signal,
        })
    }

    pub(super) fn check(&self) -> Result<(), &'static str> {
        if self.signal.aborted() {
            Err("user-denied")
        } else {
            Ok(())
        }
    }
}

// URL paths and query strings cannot be authorized by an origin-only plan.
pub(super) fn network(domain: &str, operation: &str, relay: &str) -> Option<PermissionRequirement> {
    let url = parse_relay_url(relay)?;
    if url.path() != "/" || url.query().is_some() {
        return None;
    }
    Some(PermissionRequirement {
        category: PermissionCategory::Network,
        domain: domain.into(),
        operation: operation.into(),
        scope: PermissionScope::origin(url.origin().ascii_serialization()),
    })
}
