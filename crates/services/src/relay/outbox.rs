//! Outbox service for NAP-OUTBOX #32 at 8865f73. The host can select different
//! readers per registration. Writes always use the authenticated shell router.

use kehto_runtime::{
    ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler, ServiceRuntimeContext,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::{
    bound_plan_relays, network_requirements,
    outbox_types::*,
    outbox_wire::*,
    router::{POLICY_DENIED, TIMEOUT, UNAVAILABLE, publish_failure},
};
use crate::{LegacyWarning, approval_failure};

const LEGACY: &str = "[FW-OUTBOX-LEGACY-001] Configure RuntimeAdapter.permissions and immutable OUTBOX relay planning. Host-only execution is deprecated. Warns once per service instance.";
const SUBSCRIBE: &str = "outbox.subscribe";
const QUERY: &str = "outbox.query";
const PUBLISH: &str = "outbox.publish";

/// Select an optional reader for one authenticated source. Returning `None`
/// falls through to the next reader, then to the main router.
pub type OutboxRouterSelector =
    Box<dyn FnMut(&str, Option<&ServiceRuntimeContext>) -> Option<Box<dyn OutboxRouter>> + Send>;

/// Configure source-specific read policy and a single host-owned publish route.
pub struct OutboxServiceOptions {
    /// Default reader and sole signing and publishing route.
    pub router: Box<dyn OutboxRouter>,
    /// Choose a router for getEvent, query and subscribe.
    pub get_read_router: Option<OutboxRouterSelector>,
    /// Choose a query-specific router before consulting `get_read_router`.
    pub get_query_router: Option<OutboxRouterSelector>,
}

impl OutboxServiceOptions {
    /// Use the same host router for all operations.
    pub fn new(router: impl OutboxRouter + 'static) -> Self {
        Self {
            router: Box::new(router),
            get_read_router: None,
            get_query_router: None,
        }
    }

    fn select(
        &mut self,
        window: &str,
        context: Option<&ServiceRuntimeContext>,
        query: bool,
    ) -> Option<Box<dyn OutboxRouter>> {
        if query
            && let Some(select) = &mut self.get_query_router
            && let Some(router) = select(window, context)
        {
            return Some(router);
        }
        self.get_read_router
            .as_mut()
            .and_then(|select| select(window, context))
    }
}

/// A host-driven outbox service with bounded reads and persistent subscriptions.
pub struct OutboxService {
    options: OutboxServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    reads: BTreeMap<(String, String, bool), ActiveRead>,
    planning: BTreeMap<(String, String, bool), PendingRead>,
    warning: LegacyWarning,
}

/// Create the NAP-OUTBOX handler. Call `Runtime::poll` from the host event loop
/// to deliver relay callbacks and finish bounded reads.
///
/// ```
/// use kehto_services::{OutboxRouter,OutboxServiceOptions,create_outbox_service};
/// fn attach(runtime: &mut kehto_runtime::Runtime, router: impl OutboxRouter + 'static) {
///     runtime.register_service("outbox", create_outbox_service(OutboxServiceOptions::new(router)));
/// }
/// ```
pub fn create_outbox_service(options: OutboxServiceOptions) -> OutboxService {
    OutboxService {
        options,
        runtime: None,
        reads: BTreeMap::new(),
        planning: BTreeMap::new(),
        warning: LegacyWarning::new(),
    }
}

struct Scoped<'a> {
    runtime: &'a ServiceRuntimeContext,
    budget: usize,
}

impl<'a> Scoped<'a> {
    fn new(runtime: Option<&'a ServiceRuntimeContext>) -> Option<Self> {
        let runtime = runtime?;
        Some(Self {
            runtime,
            budget: runtime.max_permission_requirements()?.saturating_sub(1),
        })
    }

    fn capture(&self, mut plan: OutboxRelayPlan) -> Result<OutboxRelayPlan, &'static str> {
        let bounded = bound_plan_relays(&plan.relays, &plan.required_relays, self.budget)?;
        plan.relays = bounded.relays;
        plan.partial |= bounded.partial;
        plan.routing.retain(|url, _| plan.relays.contains(url));
        Ok(plan)
    }

    fn approve(
        &self,
        window: &str,
        kind: &str,
        plan: &OutboxRelayPlan,
    ) -> Result<ApprovalSignal, &'static str> {
        let requirements = network_requirements("outbox", kind, &plan.relays)?;
        self.runtime
            .authorize_with_signal(window, kind, &requirements)
            .map_err(|status| approval_failure(status, POLICY_DENIED))
    }

    fn publish(
        &self,
        window: &str,
        router: &mut dyn OutboxRouter,
        event: &Value,
        options: &OutboxPublishOptions,
    ) -> Result<OutboxPublishResult, String> {
        let destinations = router.plan_publish(options)?;
        let plan = self.capture(destinations).map_err(|reason| match reason {
            "invalid relay destination" => UNAVAILABLE,
            other => other,
        })?;
        if (options.to_outbox || !options.to_inboxes.is_empty()) && plan.required_relays.is_empty()
        {
            return Err("publish plan must identify required relay destinations".into());
        }
        let signal = self.approve(window, PUBLISH, &plan)?;
        let result = router
            .publish_with_plan(event, &plan, &signal)
            .map_err(|err| publish_failure(&err).to_owned())?;
        if signal.aborted() {
            return Err(POLICY_DENIED.into());
        }
        Ok(result)
    }
}

mod reads;
use reads::{ActiveRead, PendingRead};

impl OutboxService {
    /// Capture the host-only execution warning, issued at most once per service.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = self.warning.with_sink(sink);
        self
    }

    fn publish(&mut self, window: &str, msg: &Value) -> Result<OutboxPublishResult, String> {
        let scope = Scoped::new(self.runtime.as_ref());
        guard_hints(msg, scope.is_some())?;
        let event = &msg["event"];
        if !event.is_object() {
            return Err(INVALID.into());
        }
        let options = publish_options(&msg["options"]);
        if let Some(scope) = scope {
            scope.publish(window, &mut *self.options.router, event, &options)
        } else {
            self.warning.warn_once(LEGACY);
            self.options.router.publish(event, &options)
        }
    }
}

impl ServiceHandler for OutboxService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("outbox", "1.0.0")
    }

    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let kind = msg["type"].as_str().unwrap_or_default();
        let id = msg["id"].as_str().unwrap_or_default();
        match kind {
            "outbox.getEvent" | QUERY => self.read(window, msg, kind, id, send),
            SUBSCRIBE => {
                if let Some(sub_id) = msg["subId"].as_str().filter(|s| !s.is_empty()) {
                    self.read(window, msg, kind, sub_id, send);
                }
            }
            "outbox.close" => {
                if let Some(sub_id) = msg["subId"].as_str() {
                    let key = (window.to_owned(), sub_id.to_owned(), true);
                    self.reads.remove(&key);
                    self.planning.remove(&key);
                    send(closed(sub_id, None));
                }
            }
            PUBLISH => {
                let result = self
                    .publish(window, msg)
                    .unwrap_or_else(|why| OutboxPublishResult::failure(&why));
                send(reply(kind, id, json!(result)));
            }
            "outbox.resolveRelays" => {
                let result = target(&msg["target"])
                    .map_err(str::to_owned)
                    .and_then(|target| self.options.router.resolve_relays(&target));
                send(match result {
                    Ok(plan) => reply(kind, id, json!({"plan":plan})),
                    Err(why) => rejected(kind, id, &why),
                });
            }
            _ => {}
        }
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.options
            .router
            .set_delivery_waker(context.delivery_waker());
        self.runtime = Some(context);
    }
    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.poll_plans();
        self.reads
            .retain(|(window, id, _), read| read.drain(window, id, send));
    }
    fn on_window_destroyed(&mut self, window: &str) {
        self.reads.retain(|(key, _, _), _| key != window);
        self.planning.retain(|(key, _, _), _| key != window);
    }
    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("outbox:read")) {
            self.on_window_destroyed(window);
        }
    }
    fn on_unregistered(&mut self) {
        self.reads.clear();
        self.planning.clear();
        self.options.router.set_delivery_waker(None);
        self.runtime = None;
    }
}
