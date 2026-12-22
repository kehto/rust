//! Shared device operation and event lifetime rules.

use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ApprovalFailure, ApprovalSignal, ServiceEndpoint, ServiceRuntimeContext};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard};

/// Safe protocol failure. Convert native errors at the adapter boundary so
/// OS paths, device addresses and signaling credentials cannot escape.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct DeviceError(pub(super) &'static str);

impl DeviceError {
    /// The host does not implement this feature.
    pub const UNSUPPORTED: Self = Self("unsupported");
    /// No grant covers the requested device operation.
    pub const POLICY_DENIED: Self = Self("policy denied");
    /// The user dismissed the device chooser.
    pub const USER_CANCELLED: Self = Self("user cancelled");
    /// The native platform denied access.
    pub const PERMISSION_DENIED: Self = Self("permission denied");
    /// The chosen serial port is no longer available.
    pub const PORT_UNAVAILABLE: Self = Self("port unavailable");
    /// The selected Bluetooth device is not reachable.
    pub const DEVICE_UNAVAILABLE: Self = Self("device unavailable");
    /// The selected device could not be opened.
    pub const OPEN_FAILED: Self = Self("open failed");
    /// The request is malformed.
    pub const INVALID_DATA: Self = Self("invalid data");
    /// A native write failed.
    pub const WRITE_FAILED: Self = Self("write failed");
    /// A native read failed.
    pub const READ_FAILED: Self = Self("read failed");
    /// The device disconnected.
    pub const DEVICE_DISCONNECTED: Self = Self("device disconnected");
    /// The GATT service is missing.
    pub const SERVICE_NOT_FOUND: Self = Self("service not found");
    /// The GATT characteristic is missing.
    pub const CHARACTERISTIC_NOT_FOUND: Self = Self("characteristic not found");
    /// The GATT descriptor is missing.
    pub const DESCRIPTOR_NOT_FOUND: Self = Self("descriptor not found");
    /// The peripheral does not support this operation.
    pub const OPERATION_NOT_SUPPORTED: Self = Self("operation not supported");
    /// The WebRTC peer could not be reached.
    pub const PEER_UNAVAILABLE: Self = Self("peer unavailable");
    /// No approved signaling transport could be established.
    pub const SIGNALING_UNAVAILABLE: Self = Self("signaling unavailable");
    /// The requested peer or room scheme is unavailable.
    pub const UNSUPPORTED_SCOPE: Self = Self("unsupported scope");
    /// No session belongs to this caller with the given ID.
    pub const SESSION_NOT_FOUND: Self = Self("session not found");
    /// The session ended during an operation.
    pub const SESSION_CLOSED: Self = Self("session closed");
    /// The session's announced payload limit would be exceeded.
    pub const PAYLOAD_TOO_LARGE: Self = Self("payload too large");
}

/// Return only public, bounded errors from a device callback.
pub type DeviceResult<T> = Result<T, DeviceError>;

/// The device drafts do not enumerate host capacity or UI failures.
/// Keep the web toolkit's explicit distinction between these and denials.
impl From<ApprovalFailure> for DeviceError {
    fn from(status: ApprovalFailure) -> Self {
        Self(crate::approval_failure(status, "policy denied"))
    }
}

pub(super) fn permissions(
    runtime: Option<&ServiceRuntimeContext>,
) -> DeviceResult<&ServiceRuntimeContext> {
    runtime
        .filter(|r| r.max_permission_requirements().is_some())
        .ok_or(DeviceError(crate::APPROVAL_UNAVAILABLE))
}

pub(super) fn authorize(
    runtime: &ServiceRuntimeContext,
    window: &str,
    operation: &str,
    requirements: &[PermissionRequirement],
) -> DeviceResult<ApprovalSignal> {
    Ok(runtime.authorize_with_signal(window, operation, requirements)?)
}

pub(super) fn reply(message: &Value, result: DeviceResult<Value>) -> Value {
    let mut reply = match result {
        Ok(fields) => fields,
        Err(error) => json!({"error":error.0}),
    };
    reply["type"] = json!(format!(
        "{}.result",
        message["type"].as_str().unwrap_or_default()
    ));
    reply["id"] = json!(message["id"].as_str().unwrap_or_default());
    reply
}

#[derive(Default)]
struct Delivery {
    session_id: Option<String>,
    pending: Vec<Value>,
    closing: bool,
    closed: bool,
}

/// A context can be cloned into a host read loop. Its queue and its live
/// registration are shared across clones, even if a session ID is reused.
#[derive(Clone)]
pub(super) struct Events {
    wire_type: &'static str,
    endpoint: ServiceEndpoint,
    signal: ApprovalSignal,
    state: Arc<Mutex<Delivery>>,
}

impl Events {
    pub(super) fn new(
        wire_type: &'static str,
        endpoint: ServiceEndpoint,
        signal: ApprovalSignal,
    ) -> Self {
        Self {
            wire_type,
            endpoint,
            signal,
            state: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, Delivery> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A closed transport needs no further native teardown. An aborted
    /// permission alone still requires the host to release its resource.
    pub(super) fn ended(&self) -> bool {
        self.state().closed
    }

    pub(super) fn live(&self) -> bool {
        !self.ended() && !self.signal.aborted() && self.endpoint.is_current()
    }

    fn envelope(&self, session_id: &str, mut event: Value) -> Value {
        event["sessionId"] = json!(session_id);
        json!({"type":self.wire_type, "event":event})
    }

    pub(super) fn emit(&self, event: Value) -> bool {
        self.emit_with_signal(event, &self.signal)
    }

    pub(super) fn emit_with_signal(&self, event: Value, signal: &ApprovalSignal) -> bool {
        let mut state = self.state();
        if state.closed || self.signal.aborted() || !self.endpoint.is_current() {
            return false;
        }
        let terminal = event["type"] == "closed";
        state.closed = terminal;
        if state.closing {
            return false;
        }
        if let Some(id) = &state.session_id {
            // The session or a narrower GATT subscription may close before
            // the embedding event loop drains its outgoing queue.
            return self
                .endpoint
                .push_with_signal(self.envelope(id, event), signal);
        }
        // While a backend opens, retain only bounded early events. Always
        // preserve the final disconnect after an accepted open.
        if state.pending.len() >= 32 && !terminal {
            return false;
        }
        state.pending.push(event);
        true
    }

    /// The adapter cannot set the window or session on an event. WebRTC state
    /// may precede the result. Serial data and terminal events follow it.
    pub(super) fn publish(&self, id: &str, result: Value, send: &mut dyn FnMut(Value)) {
        let pending = {
            let mut state = self.state();
            state.session_id = Some(id.into());
            std::mem::take(&mut state.pending)
        };
        let (early, late): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|event| self.wire_type == "webrtc.event" && event["type"] == "state");
        for event in early {
            send(self.envelope(id, event));
        }
        send(result);
        for event in late {
            send(self.envelope(id, event));
        }
    }

    pub(super) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.pending.clear();
        self.signal.cancel();
    }

    pub(super) fn closing(&self, closing: bool) {
        self.state().closing = closing;
    }

    pub(super) fn revoke(&self, id: &str) {
        let mut state = self.state();
        if !state.closed {
            state.closed = true;
            self.endpoint
                .push(self.envelope(id, json!({"type":"closed","reason":"policy denied"})));
        }
    }
}
