//! Instrument denial paths without granting an applet access to host controls.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use kehto_rate_limit::{
    RateLimitError,
    legacy::{
        Decision, EvaluateResult, FirewallStateContainer, NappletPolicy, Observation,
        create_firewall_state,
    },
};
use kehto_runtime::{AclObserver, LegacyFirewallAdapter, RuntimeAdapter};
use serde_json::{Value, json};

// The web denial fixture keys a rule to the authenticated window, not an
// applet's claimed identity. Two probes can share the same signed manifest.
struct EndpointFirewall(FirewallStateContainer);

impl LegacyFirewallAdapter for EndpointFirewall {
    fn evaluate(&mut self, request: &Observation) -> Result<EvaluateResult, RateLimitError> {
        let mut scoped = request.clone();
        scoped.napplet = request
            .init_key
            .clone()
            .expect("runtime supplies a bound window");
        self.0.evaluate(&scoped)
    }

    fn reset_init_budget(&mut self, window: &str) {
        self.0.reset_init_budget(window);
        self.0.set_policy(window, NappletPolicy::Allow);
    }

    fn set_policy(&mut self, window: &str, policy: NappletPolicy) {
        self.0.set_policy(window, policy);
    }

    fn persist(&mut self) {
        self.0.persist();
    }

    fn load(&mut self) {
        self.0.load();
    }
}

#[derive(Default)]
struct State {
    firewall_rejections: BTreeMap<String, usize>,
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

    pub(super) fn install_legacy(&self, adapter: &mut RuntimeAdapter) {
        let state = self.0.clone();
        adapter.legacy_firewall = Some(Box::new(EndpointFirewall(create_firewall_state(None))));
        adapter.on_firewall_event = Some(Box::new(move |event| {
            if event.verdict.decision == Decision::Reject {
                let mut observed = state.lock().expect("private policy observer");
                *observed
                    .firewall_rejections
                    .entry(event.window_id.into())
                    .or_default() += 1;
            }
        }));
    }

    pub(super) fn firewall_rejections(&self, endpoint: &str) -> usize {
        self.0
            .lock()
            .expect("private policy observer")
            .firewall_rejections
            .get(endpoint)
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn rejections(&self) -> usize {
        let state = self.0.lock().expect("private policy observer");
        state.acl_rejections + state.firewall_rejections.values().sum::<usize>()
    }

    pub(super) fn snapshot(&self, sent: usize) -> Value {
        let state = self.0.lock().expect("private policy observer");
        json!({
            "aclRejected":state.acl_rejections, "aclAllowed":state.acl_allows,
            "firewallRejected":state.firewall_rejections.values().sum::<usize>(), "backendSent":sent,
        })
    }
}
