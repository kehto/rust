//! Instrument denial paths without granting an applet access to host controls.

use std::sync::{Arc, Mutex};

use kehto_runtime::{
    AclObserver, ApprovalFailure, PermissionAdapter, PermissionRequirement, PermissionRuleAction,
    RuntimePermissions,
};
use kehto_shell::{MessageFilter, NappletMessageDecision, OriginIdentity};
use serde_json::{Value, json};

#[derive(Default)]
struct State {
    blocked: Option<(String, RuntimePermissions)>,
    firewall_rejections: usize,
    acl_rejections: usize,
    acl_allows: usize,
}

#[derive(Default, Clone)]
pub(super) struct PolicyProbe(Arc<Mutex<State>>);

impl PolicyProbe {
    pub(super) fn acl_observer(&self) -> AclObserver {
        let state = self.0.clone();
        Box::new(move |_, verdict| {
            let mut observed = state.lock().expect("private policy observer");
            if verdict.allowed {
                observed.acl_allows += 1;
            } else {
                observed.acl_rejections += 1;
            }
        })
    }

    pub(super) fn block(&self, window: &str, identity: &OriginIdentity) -> bool {
        let mut firewall = RuntimePermissions::new(PermissionAdapter {
            default_decision: Some(Box::new(|_, _| PermissionRuleAction::Deny)),
            ..PermissionAdapter::default()
        })
        .expect("valid in-memory policy configuration");
        if firewall
            .register(window, identity.principal(), &identity.aggregate_hash)
            .is_err()
        {
            return false;
        }
        self.0.lock().expect("private policy observer").blocked = Some((window.into(), firewall));
        true
    }

    pub(super) fn release(&self) {
        self.0.lock().expect("private policy observer").blocked = None;
    }

    pub(super) fn rejections(&self) -> usize {
        self.0
            .lock()
            .expect("private policy observer")
            .acl_rejections
    }

    pub(super) fn snapshot(&self, calls: usize) -> Value {
        let state = self.0.lock().expect("private policy observer");
        json!({
            "aclRejected":state.acl_rejections, "aclAllowed":state.acl_allows,
            "firewallRejected":state.firewall_rejections, "backendSent":calls,
        })
    }

    pub(super) fn filter(&self) -> MessageFilter {
        let state = self.0.clone();
        Box::new(move |window, request| {
            let mut policy = state.lock().expect("private policy observer");
            let Some((target, firewall)) = &mut policy.blocked else {
                return NappletMessageDecision::Dispatch;
            };
            if window != target {
                return NappletMessageDecision::Dispatch;
            }
            let kind = request["type"].as_str().expect("typed shell message");
            let (domain, _) = kind.split_once('.').expect("validated shell operation");
            let needed = PermissionRequirement::interface(domain);
            if matches!(
                firewall.authorize(window, kind, &[needed]),
                Err(ApprovalFailure::Denied)
            ) {
                policy.firewall_rejections += 1;
            }
            // Only a named probe frame is put in this mode. Any undecidable
            // operation on it also fails closed, without counting as a denial.
            NappletMessageDecision::Drop
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProbeManifest, verified_probe};

    #[test]
    fn only_a_policy_denial_for_the_bound_principal_counts() {
        let policy = PolicyProbe::default();
        let mut identity = OriginIdentity::from(&verified_probe(ProbeManifest::Named));
        let mut filter = policy.filter();
        let request = json!({"type":"storage.get","id":"read","key":"a"});
        assert!(policy.block("first", &identity));
        assert_eq!(filter("second", &request), NappletMessageDecision::Dispatch);
        assert_eq!(filter("first", &request), NappletMessageDecision::Drop);
        assert_eq!(policy.snapshot(0)["firewallRejected"], 1);
        policy
            .0
            .lock()
            .unwrap()
            .blocked
            .as_mut()
            .unwrap()
            .1
            .retire("first");
        assert_eq!(filter("first", &request), NappletMessageDecision::Drop);
        assert_eq!(policy.snapshot(0)["firewallRejected"], 1);
        policy.release();
        assert_eq!(filter("first", &request), NappletMessageDecision::Dispatch);
        identity.aggregate_hash.clear();
        assert!(!policy.block("first", &identity));
    }
}
