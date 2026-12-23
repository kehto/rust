//! Single-document host. No data payload crosses the JS/Wasm boundary.

use kehto_nip::verify_artifact;
use kehto_shell::{
    FlowCancellation, FlowCloseReason as Reason, FlowCommand as Command, FlowDecision as Decision,
    FlowInput as Input, FlowPayload as Payload, FlowService, FlowSpec, FrameId, Runtime,
    ShellBridge, WEB_FLOW_JS, WEB_PROJECTION_JS, create_shell_bridge,
};
use std::sync::mpsc::{Receiver, channel};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::{JsError as HostError, wasm_bindgen};
#[cfg(not(target_arch = "wasm32"))]
type HostError = Box<dyn std::error::Error>;

fn ticks(value: f64) -> Option<u64> {
    (value.fract() == 0.0 && (0.0..=kehto_shell::FLOW_MAX_TICK as f64).contains(&value))
        .then_some(value as u64)
}

fn charge(bytes: f64) -> Payload {
    match ticks(bytes) {
        Some(size) if size <= kehto_shell::FLOW_MAX_BYTES as u64 => Payload::Bytes(size as usize),
        Some(_) => Payload::Overloaded,
        None => Payload::Invalid,
    }
}

/// Self-contained parent module, including the trusted transport.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn projection() -> String {
    WEB_PROJECTION_JS.into()
}

/// Optional host API for FLOW. Load this on the trusted side only.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn service() -> String {
    WEB_FLOW_JS.into()
}

/// One live verified document. Keep the instance in the private mount callbacks.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Processor {
    bridge: ShellBridge,
    frame: FrameId,
    srcdoc: String,
    withdrawn: Receiver<String>,
}

impl Processor {
    fn apply(&mut self, id: &str, command: Command) -> Decision {
        self.bridge.flow_command(self.frame, id, command)
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl Processor {
    /// Verify the original bytes and explicitly grant only FLOW.
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(manifest: &str, html: &[u8]) -> Result<Processor, HostError> {
        let artifact = verify_artifact(&serde_json::from_str(manifest)?, html)?;
        let mut runtime = Runtime::default();
        let (retired, withdrawn) = channel();
        let service = FlowService::new(move |_, id| {
            let _ = retired.send(id.to_owned());
        });
        runtime.register_service("flow", service);
        let mut bridge = create_shell_bridge(runtime);
        let prepared = bridge.prepare_napplet("processor", &artifact, ["flow"])?;
        Ok(Self {
            bridge,
            frame: prepared.frame_id,
            srcdoc: prepared.srcdoc,
            withdrawn,
        })
    }

    /// The freshly prepared document, consumed once before mounting.
    pub fn document(&mut self) -> String {
        std::mem::take(&mut self.srcdoc)
    }

    /// Invoke only on a fresh, authenticated port handoff.
    pub fn hello(&mut self) -> bool {
        self.bridge.accept_hello(self.frame)
    }

    /// Open using the host offer. The runtime mints the ID.
    pub fn open(&mut self, format: String, frequency: f64, capacity: f64) -> Option<String> {
        let spec = FlowSpec {
            format,
            ticks_per_second: ticks(frequency)?,
            capacity: ticks(capacity)?.try_into().ok()?,
        };
        match self.apply("", Command::Open(spec)) {
            Decision::Opened(id) => Some(id),
            _ => None,
        }
    }

    /// Reserve a credit for validated input before posting to the private port.
    pub fn pull(&mut self, id: &str, start: f64, length: f64, bytes: f64) -> Option<String> {
        let operation = Command::Pull {
            start: ticks(start)?,
            length: ticks(length)?,
            payload: charge(bytes),
        };
        match self.apply(id, operation) {
            Decision::Pulled(key) => Some(key),
            _ => None,
        }
    }

    /// Withdraw one interval.
    pub fn cancel(&mut self, id: &str, key: String, reason: &str) -> bool {
        let reason = match reason {
            "cancelled" => FlowCancellation::Cancelled,
            "expired" => FlowCancellation::Expired,
            _ => return false,
        };
        self.apply(id, Command::Cancel(key, reason)) == Decision::Accepted
    }

    /// Check authority and size independently of pull capacity.
    pub fn signal(&mut self, id: &str, bytes: f64) -> bool {
        self.apply(id, Command::Signal(charge(bytes))) == Decision::Accepted
    }

    /// Check metadata measured by the trusted parent, never processor claims.
    pub fn receive(
        &mut self,
        id: &str,
        kind: &str,
        key: String,
        status: &str,
        bytes: f64,
    ) -> String {
        let payload = match status {
            "ok" => charge(bytes),
            "overloaded" => Payload::Overloaded,
            _ => Payload::Invalid,
        };
        let input = match kind {
            "flow.close" => Input::Close,
            "flow.pull.result" => Input::Result(key, payload),
            "flow.signal" => Input::Signal(payload),
            _ => Input::Invalid,
        };
        match self.apply(id, Command::Receive(input)) {
            Decision::Accepted => "accepted",
            Decision::Ignored => "ignored",
            Decision::Closed(Reason::Invalid) => "invalid",
            Decision::Closed(Reason::Overloaded) => "overloaded",
            Decision::Closed(Reason::Closed) => "closed",
            _ => "revoked",
        }
        .into()
    }

    /// Retire the given handle synchronously.
    pub fn close(&mut self, id: &str, reason: &str) -> bool {
        let reason = match reason {
            "closed" => Reason::Closed,
            "revoked" => Reason::Revoked,
            "failed" => Reason::Failed,
            "overloaded" => Reason::Overloaded,
            "invalid" => Reason::Invalid,
            _ => return false,
        };
        self.apply(id, Command::Close(reason)) == Decision::Closed(reason)
    }

    /// Revoke this exact mount and report the active handles to its binding.
    pub fn revoke(&mut self) -> Vec<String> {
        self.bridge.close_frame(self.frame);
        self.withdrawn.try_iter().collect()
    }
}

#[cfg(test)]
mod tests;
