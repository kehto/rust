//! Revocation survives a handoff to a worker, frame queue or native UI loop.

use crate::{Runtime, SessionToken, resolve_capabilities_nap, results::field};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

/// One recipient's authority at enqueue time. A host may keep this handle
/// with an encoded payload. A later grant never revives a cancelled delivery.
#[derive(Clone, Debug)]
pub struct DeliveryLease(Weak<()>);

impl DeliveryLease {
    /// Check just before writing to the destination transport. Always verify
    /// that the transport still belongs to the original document as well.
    pub fn is_revoked(&self) -> bool {
        self.0.strong_count() == 0
    }
}

impl PartialEq for DeliveryLease {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for DeliveryLease {}

/// A message queued for one particular document. Recheck
/// [`crate::Runtime::is_current`] and [`Self::is_revoked`] before a delayed handoff.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Delivery {
    /// Host transport address.
    pub window_id: String,
    /// Opaque registration identity, retained on the trusted side.
    pub token: SessionToken,
    /// Only this field goes on the NAP port.
    pub message: Value,
    lease: DeliveryLease,
    check_interface: bool,
}

impl Delivery {
    /// Carry revocation state separately when the host transforms the payload.
    pub fn lease(&self) -> DeliveryLease {
        self.lease.clone()
    }

    /// Has the host since withdrawn this authority, provider or registration?
    pub fn is_revoked(&self) -> bool {
        self.lease.is_revoked()
    }

    // Deferred service events have no incoming request authorizing the
    // interface. Verify it immediately before the final queue handoff.
    pub(crate) fn deferred(mut self) -> Self {
        self.check_interface = true;
        self
    }
}

// One owner per live window and authorization scope, independent of how many
// messages the transport buffers. Only the runtime can hold a strong reference.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Scope {
    window: String,
    domain: String,
    capability: Option<&'static str>,
}

impl Scope {
    fn new(window: &str, message: &Value) -> Self {
        let kind = field(message, "type");
        let domain = kind.split('.').next().unwrap_or_default();
        let operation = kind
            .strip_suffix(".result")
            .or_else(|| kind.strip_suffix(".error"))
            .unwrap_or(kind);
        let caps = resolve_capabilities_nap(operation);
        // NAP-INC requires both endpoints to see handle creation before
        // terminal closure, including a close caused by ACL withdrawal.
        let lifecycle = matches!(
            kind,
            "inc.channel.opened" | "inc.channel.open.result" | "inc.channel.closed"
        );
        let capability = match kind {
            "keys.action" | "keys.bindings" => Some("keys:bind"),
            _ if lifecycle => None,
            _ => caps.sender_cap.or(caps.recipient_cap),
        };
        Self {
            window: window.into(),
            domain: if lifecycle {
                String::new()
            } else {
                domain.into()
            },
            capability,
        }
    }
}

#[derive(Default)]
pub(crate) struct DeliveryLeases(RefCell<BTreeMap<Scope, Arc<()>>>);

impl DeliveryLeases {
    pub(crate) fn issue(&self, token: &SessionToken, message: Value) -> Delivery {
        let scope = Scope::new(token.window_id(), &message);
        let mut leases = self.0.borrow_mut();
        let lease = DeliveryLease(Arc::downgrade(leases.entry(scope).or_default()));
        Delivery {
            window_id: token.window_id().into(),
            token: token.clone(),
            message,
            lease,
            check_interface: false,
        }
    }

    pub(crate) fn retire(&mut self, window: &str) {
        self.0.get_mut().retain(|scope, _| scope.window != window);
    }

    pub(crate) fn detach(&mut self, domain: &str, window: Option<&str>) {
        self.0.get_mut().retain(|scope, _| {
            scope.domain != domain || window.is_some_and(|id| id != scope.window)
        });
    }

    pub(crate) fn revoke(&mut self, window: &str, cap: Option<&str>) {
        self.0.get_mut().retain(|scope, _| {
            scope.window != window
                || scope.domain.is_empty()
                || cap.is_some_and(|value| scope.capability != Some(value))
        });
    }
}

impl Runtime {
    pub(crate) fn release_outgoing(&mut self) -> Vec<Delivery> {
        // The lock can be acquired by another worker during a service drain.
        // Keep the entire ordered batch until one policy snapshot can cover it.
        let Ok(policy) = self.permissions.as_ref().map(|p| p.try_lock()).transpose() else {
            return Vec::new();
        };
        std::mem::take(&mut self.outgoing)
            .into_iter()
            .filter(|item| {
                if item.is_revoked() || !self.sessions.is_current(&item.token) {
                    return false;
                }
                policy.as_ref().is_none_or(|manager| {
                    self.permission_is_current(&item.window_id, manager)
                        && (!item.check_interface
                            || field(&item.message, "type").split_once('.').is_some_and(
                                |(domain, _)| manager.has_interface(&item.window_id, domain),
                            ))
                })
            })
            .collect()
    }
}
