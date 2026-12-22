use std::collections::{BTreeSet, HashSet};
use std::sync::{Mutex, TryLockError};

use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use serde_json::Value;
use url::Url;

use super::{RelayHandler, is_shell_kind_query};
use crate::RelayOperationPlan;
use crate::permissions::{ApprovalFailure, ApprovalSignal, RuntimePermissions};

use super::failure::{INVALID_DESTINATION, TOO_MANY};
pub(super) const REFUSED: &str = "relay authorization unavailable or denied";
pub(super) const CANCELLED: &str = "relay authorization cancelled";
pub(super) const UNPLANNED: &str = "relay service requires explicit planned execution";
pub(super) const NO_PUBLISH_PLAN: &str = "relay operation requires explicit planned execution";
const NETWORK_WARNING: &str = "[FW-RELAY-NETWORK-LEGACY-001] Configure RuntimeAdapter.permissions for relay destination approval. Unhinted host routing without approval is deprecated. Warned once per relay handler.";
const HINT_WARNING: &str = "[KEHTO_COMPAT_RELAY_QUERY_HINT] Use relay.subscribe with options.relay and collect until EOSE. relay.query.relay is a Kehto extension. Warned once per relay handler.";
pub(super) const SERVICE_WARNING: &str = "[FW-RELAY-SERVICE-LEGACY-001] Implement plan_relay_operation and execute_relay_operation. The unplanned service was denied. Warned once per relay handler.";

/// Validate destinations and request one network grant per unique WebSocket origin.
///
/// Paths and query strings remain part of the execution plan. The selected
/// transport must still apply host DNS and destination policy before connecting.
pub fn relay_requirements(
    plan: &RelayOperationPlan,
) -> Result<Vec<PermissionRequirement>, &'static str> {
    scoped_requirements(plan, None)
}

fn scoped_requirements(
    plan: &RelayOperationPlan,
    requested: Option<&str>,
) -> Result<Vec<PermissionRequirement>, &'static str> {
    let mut origins = BTreeSet::new();
    let mut requirements = vec![PermissionRequirement::interface("relay")];
    for raw in &plan.relay_urls {
        let url = relay_url(raw)?;
        // A provider cannot turn a scoped subscription into a different connection.
        if let Some(value) = requested
            && (plan.relay_urls.len() != 1 || relay_url(value)? != url)
        {
            return Err(INVALID_DESTINATION);
        }
        let origin = url.origin().ascii_serialization();
        if origins.insert(origin.clone()) {
            requirements.push(PermissionRequirement {
                category: PermissionCategory::Network,
                domain: "relay".into(),
                operation: "relay.network".into(),
                scope: PermissionScope::origin(origin),
            });
        }
    }
    Ok(requirements)
}

fn relay_url(raw: &str) -> Result<Url, &'static str> {
    if raw.bytes().any(|b| b <= b' ' || b == b'\\' || b == b'#') {
        return Err(INVALID_DESTINATION);
    }
    let url = Url::parse(raw).map_err(|_| INVALID_DESTINATION)?;
    if !matches!(url.scheme(), "ws" | "wss")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(INVALID_DESTINATION);
    }
    Ok(url)
}

pub(super) fn filters(message: &Value) -> &[Value] {
    message["filters"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) fn hint(message: &Value) -> Option<&str> {
    message["relay"].as_str().filter(|s| !s.is_empty())
}

fn approval_error(error: ApprovalFailure) -> &'static str {
    match error {
        ApprovalFailure::Capacity => "approval capacity reached",
        ApprovalFailure::Busy => "approval busy",
        ApprovalFailure::Unavailable => "approval unavailable",
        ApprovalFailure::Cancelled | ApprovalFailure::Denied => REFUSED,
    }
}

impl RelayHandler {
    pub(super) fn warn_once(&mut self, warning: &'static str) {
        if self.warned.insert(warning) {
            (self.options.warn)(warning);
        }
    }

    pub(super) fn fallback_plan(
        &mut self,
        message: &Value,
        operation: &str,
    ) -> Result<RelayOperationPlan, &'static str> {
        let read = matches!(operation, "subscribe" | "query");
        let filters = if read { filters(message) } else { &[] };
        let pool = self.options.relay_pool.as_mut();
        let local = read
            && (is_shell_kind_query(filters)
                || (operation == "query" && !pool.as_ref().is_some_and(|p| p.is_available())));
        let relay_urls = if local {
            Vec::new()
        } else if let Some(pool) = pool {
            if let Some(hint) = hint(message).filter(|_| read) {
                vec![hint.to_owned()]
            } else {
                pool.select_relay_tier(filters)
            }
        } else if read {
            return Err("relay adapter requires explicit planned execution");
        } else {
            return Err(NO_PUBLISH_PLAN);
        };
        Ok(RelayOperationPlan {
            operation: operation.into(),
            relay_urls,
            local_only: local,
        })
    }

    pub(super) fn authorize(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &mut RelayOperationPlan,
        permissions: Option<&Mutex<RuntimePermissions>>,
    ) -> Result<ApprovalSignal, &'static str> {
        let mut seen = HashSet::new();
        plan.relay_urls.retain(|url| seen.insert(url.clone()));
        let operation = message["type"].as_str().unwrap_or_default();
        let network = !plan.relay_urls.is_empty();
        let requested =
            hint(message).filter(|_| matches!(operation, "relay.subscribe" | "relay.query"));
        let requirements = scoped_requirements(plan, requested)?;
        let Some(manager) = permissions else {
            if requested.is_some() && network {
                return Err(REFUSED);
            }
            if network {
                self.warn_once(NETWORK_WARNING);
            }
            return Ok(ApprovalSignal::default());
        };
        let signal = {
            // The grant prompt may re-enter a native event loop. Fail busy
            // instead of blocking that same loop on its own permission lock.
            let mut manager = manager.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => "approval busy",
                TryLockError::Poisoned(_) => "approval unavailable",
            })?;
            if requirements.len() > manager.max_requirements() {
                return Err(TOO_MANY);
            }
            manager
                .authorize(window_id, operation, &requirements)
                .map_err(approval_error)?
        };
        // Query hints are a Kehto compatibility extension. Only a scoped
        // subscription is normative in NAP-RELAY #2 at 9f30b35.
        if operation == "relay.query" && requested.is_some() && network && !signal.aborted() {
            self.warn_once(HINT_WARNING);
        }
        Ok(signal)
    }
}
