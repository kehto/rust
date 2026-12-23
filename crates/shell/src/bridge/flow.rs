use super::{FrameId, ShellBridge};
use crate::ShellRuntime;
use kehto_runtime::{FlowCommand, FlowDecision, Runtime, SessionToken};

/// An ordered connection to the FLOW scheduler on the owner of the session.
/// Implementations must reject commands once the authenticated endpoint expires.
pub trait FlowRuntime: ShellRuntime {
    /// Apply one operation synchronously. Keep any buffers in the projection.
    fn apply_flow(&mut self, token: &SessionToken, id: &str, command: FlowCommand) -> FlowDecision;
}

impl FlowRuntime for Runtime {
    fn apply_flow(&mut self, token: &SessionToken, id: &str, command: FlowCommand) -> FlowDecision {
        self.flow_command(token, id, command)
    }
}

impl<R: FlowRuntime> ShellBridge<R> {
    /// Apply one FLOW operation on an exact trusted mount, after hello.
    ///
    /// The mount supplies the frame identifier. Never look it up from a
    /// processor message or retarget by window name. This distinct control
    /// path keeps opaque data out of JSON filters and delivery queues.
    /// Use the capability hooks to restrict FLOW to approved documents.
    pub fn flow_command(
        &mut self,
        frame_id: FrameId,
        id: &str,
        command: FlowCommand,
    ) -> FlowDecision {
        let Some(frame) = self.registry.frames.get(&frame_id) else {
            return FlowDecision::Ignored;
        };
        if !frame.environment.capabilities.supports("flow")
            || frame.token().is_none()
            || !self.check_runtime()
            || (!matches!(command, FlowCommand::Close(_)) && !self.check_binding(frame_id))
        {
            return FlowDecision::Refused;
        }
        let token = self.registry.frames[&frame_id]
            .token()
            .expect("checked binding");
        self.runtime.apply_flow(token, id, command)
    }
}
