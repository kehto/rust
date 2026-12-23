use super::{
    FLOW_MAX_CAPACITY, FLOW_MAX_FORMAT_UNITS, FLOW_MAX_OPEN, FLOW_MAX_TICK, FlowCommand,
    FlowDecision as Decision, FlowSpec, budget::Budget, state::Flow,
};
use crate::{Runtime, ServiceDescriptor, ServiceHandler, SessionToken};
use serde_json::Value;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

struct Endpoint {
    token: SessionToken,
    flows: BTreeMap<String, Flow>,
    budget: Budget,
}

type Withdraw = Box<dyn FnMut(&SessionToken, &str) + Send>;

/// Opt-in FLOW service. Register under `flow` on the runtime owning the sessions.
/// The runtime keeps only bounded control state. The projection retains data.
///
/// ```
/// use kehto_runtime::{FlowCommand, FlowDecision, FlowService, FlowSpec, Runtime, SessionEntry};
/// let mut runtime = Runtime::default();
/// runtime.register_service("flow", FlowService::new(|token, id| {
///     // Retire this exact processor handle after host revocation.
///     let _ = (token, id);
/// }));
/// let token = runtime.register_session(
///     SessionEntry::new("tab", "processor", "verified").with_domains(["flow"]));
/// let spec = FlowSpec { format: "thumbnail".into(), ticks_per_second: 25,
///     capacity: 2 };
/// let opened = runtime.flow_command(&token, "", FlowCommand::Open(spec));
/// assert!(matches!(opened, FlowDecision::Opened(_)));
/// ```
pub struct FlowService {
    endpoints: BTreeMap<String, Endpoint>,
    withdraw: Withdraw,
}

impl FlowService {
    /// Receive one withdrawal for each active flow on host revocation,
    /// replacement, unregister or shutdown. Notify the consumer and send
    /// `flow.closed` with `revoked` if the original port is still reachable.
    /// Schedule work without reentering the runtime. Ordinary closes return
    /// [`super::FlowDecision::Closed`] directly and never call this hook.
    pub fn new(withdraw: impl FnMut(&SessionToken, &str) + Send + 'static) -> Self {
        Self {
            endpoints: BTreeMap::new(),
            withdraw: Box::new(withdraw),
        }
    }

    fn open(&mut self, token: &SessionToken, spec: FlowSpec, serial: &mut u64) -> Decision {
        if spec.format.is_empty()
            || spec
                .format
                .encode_utf16()
                .nth(FLOW_MAX_FORMAT_UNITS)
                .is_some()
            || !(1..=FLOW_MAX_TICK).contains(&spec.ticks_per_second)
            || !(1..=FLOW_MAX_CAPACITY).contains(&spec.capacity)
            || *serial == u64::MAX
        {
            return Decision::Refused;
        }
        let endpoint = self
            .endpoints
            .entry(token.window_id().into())
            .or_insert_with(|| Endpoint {
                token: token.clone(),
                flows: BTreeMap::new(),
                budget: Budget::default(),
            });
        if endpoint.flows.len() >= FLOW_MAX_OPEN {
            return Decision::Refused;
        }
        *serial += 1;
        let id = serial.to_string();
        endpoint.flows.insert(id.clone(), Flow::new(spec));
        Decision::Opened(id)
    }

    fn apply(&mut self, token: &SessionToken, id: &str, command: FlowCommand) -> Decision {
        let Some(endpoint) = self.endpoints.get_mut(token.window_id()) else {
            return Decision::Ignored;
        };
        let Some(flow) = endpoint.flows.get_mut(id) else {
            return Decision::Ignored;
        };
        let result = flow.apply(command, &mut endpoint.budget);
        if matches!(result, Decision::Closed(_)) {
            flow.release(&mut endpoint.budget.pending);
            endpoint.flows.remove(id);
        }
        result
    }

    fn retire(&mut self, endpoint: Endpoint) {
        for id in endpoint.flows.keys() {
            let _ = catch_unwind(AssertUnwindSafe(|| (self.withdraw)(&endpoint.token, id)));
        }
    }
}

impl ServiceHandler for FlowService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("flow", env!("CARGO_PKG_VERSION"))
    }

    fn flow_service(&mut self) -> Option<&mut Self> {
        Some(self)
    }

    // Only the authenticated control path accepts FLOW traffic. Generic
    // service dispatch lacks the exact session token and opaque payload.
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}

    fn on_window_destroyed(&mut self, window: &str) {
        if let Some(endpoint) = self.endpoints.remove(window) {
            self.retire(endpoint);
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() {
            self.on_window_destroyed(window);
        }
    }

    fn on_unregistered(&mut self) {
        for endpoint in std::mem::take(&mut self.endpoints).into_values() {
            self.retire(endpoint);
        }
    }
}

impl Runtime {
    /// Apply one trusted operation to a live, explicitly granted processor.
    /// Use the token from the authenticated port and the ID returned on open.
    /// Hand off each accepted message before another command or policy change.
    /// If this fails, immediately submit `Close(Failed)` for that same ID.
    /// No generic extension, peer address or unrelated ACL bit can open a flow.
    pub fn flow_command(
        &mut self,
        token: &SessionToken,
        id: &str,
        command: FlowCommand,
    ) -> Decision {
        let window = token.window_id();
        if !self.sessions.is_current(token) {
            return Decision::Ignored;
        }
        // The exact session token still gates teardown. A busy approval
        // provider must never prevent retiring accepted work.
        let unavailable = self.apply_invalidations().is_err();
        if !matches!(command, FlowCommand::Close(_))
            && (unavailable
                || !self
                    .sessions
                    .get_entry_by_window_id(window)
                    .is_some_and(|entry| entry.domains.is_some())
                || !self.can_access(window, "flow"))
        {
            return Decision::Refused;
        }
        let Some(service) = self.services.get_mut("flow").and_then(|s| s.flow_service()) else {
            return Decision::Refused;
        };
        if id.is_empty() {
            return match command {
                FlowCommand::Open(spec) => service.open(token, spec, &mut self.flow_serial),
                _ => Decision::Ignored,
            };
        }
        service.apply(token, id, command)
    }
}
