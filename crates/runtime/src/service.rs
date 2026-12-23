//! The adapter shared by local, worker-backed and mock services.

mod context;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) use context::ServicePolicy;
pub use context::{ServiceEndpoint, ServiceRuntimeContext};

/// JSON envelope exchanged with an applet. The runtime validates its direction
/// and type before dispatch. Each service validates its own payload.
pub type NappletMessage = Value;

/// A payload-free signal to schedule a delivery drain on the host's event loop.
///
/// The callback may run on a provider thread. Post an event and return without
/// entering the runtime synchronously. A wake is a hint, as revocation can
/// empty a queue before the event loop handles it.
pub type DeliveryWaker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Metadata exposed to the host when it lists registered services.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ServiceDescriptor {
    /// Service identifier, typically its NAP domain.
    pub name: String,
    /// Version of the host implementation.
    pub version: String,
    /// Human-readable description for host discovery.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl ServiceDescriptor {
    /// Create a descriptor for a named service.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            description: None,
        }
    }
}

/// A host-side decision about where a relay operation will execute.
///
/// The host authorizes this exact plan before execution. The applet cannot
/// amend it between an approval prompt and the corresponding side effect.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayOperationPlan {
    /// e.g. `subscribe`, `query`, `publish`, or `publishEncrypted`.
    pub operation: String,
    /// Normalized and deduplicated relay destinations.
    pub relay_urls: Vec<String>,
    /// True when no network transport is required.
    pub local_only: bool,
}

/// Poll a pending relay destination decision without blocking the host loop.
/// `None` means the planner is still working. Drop the poller to cancel it.
/// The runtime discards the poller after the first result.
pub type RelayPlanPoller = Box<dyn FnMut() -> Option<Result<RelayOperationPlan, String>> + Send>;

/// Map from an exact envelope type to its required ACL capability.
/// A present `None` requires the domain grant alone. Omitted types are ignored.
pub type MessageCapabilities = BTreeMap<String, Option<String>>;

/// A service attached to a runtime. The host chooses how to implement I/O.
///
/// Use `send` for replies during dispatch. For later replies, capture a
/// [`ServiceEndpoint`] from the attachment context **before** starting work.
/// An old endpoint cannot address a new applet reusing the same window ID.
///
/// ```
/// use kehto_runtime::{ServiceDescriptor, ServiceHandler};
/// use serde_json::{Value, json};
///
/// struct ReaderTheme;
///
/// impl ServiceHandler for ReaderTheme {
///     fn descriptor(&self) -> ServiceDescriptor {
///         ServiceDescriptor::new("theme", "1.0.0")
///     }
///
///     fn handle_message(&mut self, _: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
///         if msg["type"] == "theme.get" && msg["id"].is_string() {
///             let colors = json!({"background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"});
///             send(json!({"type": "theme.get.result", "id": msg["id"],
///                         "theme": {"colors": colors}}));
///         }
///     }
/// }
///
/// let mut replies = Vec::new();
/// ReaderTheme.handle_message("reader", &json!({"type":"theme.get","id":"a"}),
///     &mut |reply| replies.push(reply));
/// assert_eq!(replies[0]["id"], "a");
/// ```
pub trait ServiceHandler: Send {
    /// Describe this implementation to the host.
    fn descriptor(&self) -> ServiceDescriptor;

    /// Process one admitted request. Never derive the caller from the payload.
    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value));

    /// Declare requests for a custom domain. Built-in routes keep their own policy.
    fn message_capabilities(&self) -> MessageCapabilities {
        BTreeMap::new()
    }

    /// Declare unsolicited messages for a custom domain.
    fn push_capabilities(&self) -> MessageCapabilities {
        BTreeMap::new()
    }

    /// Retain the narrow delivery and authorization context for this registration.
    fn on_registered(&mut self, _context: ServiceRuntimeContext) {}

    /// Release resources after the service is removed or replaced.
    fn on_unregistered(&mut self) {}

    /// Release state associated with a retired document.
    fn on_window_destroyed(&mut self, _window_id: &str) {}

    /// Revoke operations gated by this capability, or all if the applet was blocked.
    fn on_capability_revoked(&mut self, _window_id: &str, _capability: Option<&str>) {}

    /// Cancel work on revocation. Handlers may retain replay information.
    fn on_permission_revoked(&mut self, window_id: &str) {
        self.on_window_destroyed(window_id);
    }

    /// Project a denied custom request to the extension's own error contract.
    fn on_permission_denied(
        &mut self,
        _window_id: &str,
        _message: &Value,
        _reason: &str,
        _send: &mut dyn FnMut(Value),
    ) {
    }

    /// Poll host events. Discard pending events when their registration ends.
    fn drain_messages(&mut self, _send: &mut dyn FnMut(&str, Value)) {}

    /// Provide the session-bound FLOW scheduler when registered as `flow`.
    /// Generic service handlers cannot claim this domain.
    fn flow_service(&mut self) -> Option<&mut crate::FlowService> {
        None
    }

    /// Expose this service's paired relay planner and executor, if any.
    /// Return `Some(self)` for a service implementing [`RelayPlanningServiceHandler`].
    /// This lookup must be side-effect free, including for worker proxies.
    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        None
    }
}

/// A relay service that both selects destinations and executes the approved plan.
/// A single contract ensures the runtime can verify both operations before
/// requesting approval, signing an event or opening a reader.
///
/// An adapter that supplies only a planner cannot be registered as a
/// planning service.
///
/// ```compile_fail,E0046
/// use kehto_runtime::{RelayOperationPlan, RelayPlanningServiceHandler, ServiceDescriptor, ServiceHandler};
/// use serde_json::Value;
/// struct PlannerOnly;
/// impl ServiceHandler for PlannerOnly {
///     fn descriptor(&self) -> ServiceDescriptor { ServiceDescriptor::new("relay", "1") }
///     fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
///     fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> { Some(self) }
/// }
/// impl RelayPlanningServiceHandler for PlannerOnly {
///     fn plan_relay_operation(&mut self, _: &str, _: &Value) -> Result<RelayOperationPlan, String> {
///         Err("no route".into())
///     }
///     // The compiler requires execute_relay_operation here.
/// }
/// ```
pub trait RelayPlanningServiceHandler: ServiceHandler + 'static {
    /// Select destinations before approval. Return an error if no safe route exists.
    fn plan_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
    ) -> Result<RelayOperationPlan, String>;

    /// Begin asynchronous planning for a provider on a worker or executor.
    /// The runtime prefers this path when it returns a poller.
    fn plan_relay_operation_async(
        &mut self,
        _window_id: &str,
        _message: &Value,
    ) -> Option<RelayPlanPoller> {
        None
    }

    /// Execute only the approved destination snapshot. Carry the signal
    /// through workers and check it before each network effect or delayed reply.
    /// A cache-only service can use [`execute_local_relay_operation`].
    fn execute_relay_operation(
        &mut self,
        window_id: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &crate::ApprovalSignal,
        send: &mut dyn FnMut(Value),
    );
}

/// Whether the service exposes both halves of the relay planning contract.
pub fn is_relay_planning_service_handler(service: &mut dyn ServiceHandler) -> bool {
    service.relay_planner().is_some()
}

/// Delegate an approved, strictly local operation to the service's ordinary
/// handler. A network plan fails with a correlated response. Cancelled work
/// stays silent, including cancellation during a batch of local replies.
pub fn execute_local_relay_operation(
    service: &mut dyn ServiceHandler,
    window_id: &str,
    message: &Value,
    plan: &RelayOperationPlan,
    signal: &crate::ApprovalSignal,
    send: &mut dyn FnMut(Value),
) {
    if signal.aborted() {
        return;
    }
    if !plan.local_only || !plan.relay_urls.is_empty() {
        send(crate::relay::missing_relay_executor(message));
        return;
    }
    service.handle_message(window_id, message, &mut |reply| {
        if !signal.aborted() {
            send(reply);
        }
    });
}

impl<T: ServiceHandler + ?Sized> ServiceHandler for Box<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        (**self).descriptor()
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        (**self).handle_message(window_id, message, send);
    }

    fn message_capabilities(&self) -> MessageCapabilities {
        (**self).message_capabilities()
    }

    fn push_capabilities(&self) -> MessageCapabilities {
        (**self).push_capabilities()
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        (**self).on_registered(context);
    }

    fn on_unregistered(&mut self) {
        (**self).on_unregistered();
    }

    fn on_window_destroyed(&mut self, window_id: &str) {
        (**self).on_window_destroyed(window_id);
    }

    fn on_capability_revoked(&mut self, window_id: &str, capability: Option<&str>) {
        (**self).on_capability_revoked(window_id, capability);
    }

    fn on_permission_revoked(&mut self, window_id: &str) {
        (**self).on_permission_revoked(window_id);
    }

    fn on_permission_denied(
        &mut self,
        window_id: &str,
        message: &Value,
        reason: &str,
        send: &mut dyn FnMut(Value),
    ) {
        (**self).on_permission_denied(window_id, message, reason, send);
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        (**self).drain_messages(send);
    }

    fn flow_service(&mut self) -> Option<&mut crate::FlowService> {
        (**self).flow_service()
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        (**self).relay_planner()
    }
}
