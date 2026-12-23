//! Registration, replacement and service endpoint lifetimes.
use crate::{
    ALL_CAPABILITIES, Identity, Runtime, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext,
    SessionEntry, runtime::wire_domain, service::ServicePolicy,
};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

impl Runtime {
    /// Attach or replace a local, worker-backed or mock service.
    pub fn register_service(
        &mut self,
        name: impl Into<String>,
        handler: impl ServiceHandler + 'static,
    ) {
        self.attach(name.into(), Box::new(handler));
    }

    pub(crate) fn attach(&mut self, name: String, mut handler: Box<dyn ServiceHandler>) {
        if self.destroyed {
            return;
        }
        if name == "flow" && handler.flow_service().is_none() {
            if self.unrouted.insert(name) {
                (self.warn)(
                    "[KEHTO_FLOW_RESERVED] Register FlowService for flow or rename the custom domain. The existing provider remains unchanged. Warned once per runtime.",
                );
            }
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
        )
        .with_waker(self.delivery_waker());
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
            self.leases.detach(wire_domain(name), None);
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
}
