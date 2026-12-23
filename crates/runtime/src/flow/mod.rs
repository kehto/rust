//! Shell-driven intervals on one explicitly granted registration (NAP-FLOW).
//!
//! A projection keeps the actual value at the transport boundary. Only its
//! validated size crosses into the scheduler. Treat this API as
//! trusted host code. Never deserialize a command supplied by a processor.
//! The caller delivers accepted operations synchronously, reports failed
//! handoffs and notifies the consumer once on a terminal decision.
//!
//! See [the pinned draft](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md).

mod budget;
mod service;
mod state;
pub use service::FlowService;

/// The largest safe integer on the wire, including the exclusive interval end.
pub const FLOW_MAX_TICK: u64 = (1 << 53) - 1;
/// Upper bound for simultaneously open flows per registration.
pub const FLOW_MAX_OPEN: usize = 256;
/// Maximum number of pending intervals on one flow.
pub const FLOW_MAX_CAPACITY: u32 = 1024;
/// Maximum UTF-16 code units in a format name on the Web projection.
pub const FLOW_MAX_FORMAT_UNITS: usize = 4096;
/// Maximum UTF-16 code units in a single error description.
pub const FLOW_MAX_ERROR_UNITS: usize = 65_536;
/// Maximum signals per direction per registration in a one-second window.
pub const FLOW_MAX_SIGNALS: usize = 4096;
/// Maximum charge for a payload and for all pending inputs on one registration.
pub const FLOW_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Immutable parameters supplied by the shell at open.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FlowSpec {
    /// Agreed, nonempty, case-sensitive format name.
    pub format: String,
    /// Positive safe integer representing one second of processor time.
    pub ticks_per_second: u64,
    /// Number of requests that can be in flight.
    pub capacity: u32,
}

/// Trusted projection's inspection of an opaque payload, including explicit null.
/// Count each distinct backing store in full once. An invalid local value
/// refuses the operation. Invalid input from the processor ends the flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlowPayload {
    /// Total charge in bytes under the agreed projection.
    Bytes(usize),
    /// Missing payload, forbidden value or structurally invalid result.
    Invalid,
    /// The inspector exhausted its byte, depth or node budget.
    Overloaded,
}

/// Why the consumer retired a pull.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlowCancellation {
    /// The consumer no longer needs this interval.
    Cancelled,
    /// A consumer-selected deadline passed.
    Expired,
}

/// Terminal reason for all outstanding work on one flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlowCloseReason {
    /// A participant ended the flow.
    Closed,
    /// The host withdrew access or retired the session.
    Revoked,
    /// A resource limit was exceeded.
    Overloaded,
    /// Recognized traffic violated the contract.
    Invalid,
    /// A handoff or processing facility failed.
    Failed,
}

/// A processor message from a private, already authenticated transport.
/// Discard unknown types. Only decode a result payload after checking the ID
/// against outstanding work using [`FlowCommand::Pending`] or a local mirror.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FlowInput {
    /// A single result. Use [`FlowPayload::Invalid`] for both or neither
    /// outcome. A missing or malformed ID is represented by an empty string.
    Result(String, FlowPayload),
    /// A processor reported a nonfatal failure for this individual request.
    Error(String, String),
    /// Ordered, unsolicited control data.
    Signal(FlowPayload),
    /// A processor requested closure.
    Close,
    /// Wrong direction or malformed recognized traffic.
    Invalid,
}

/// Operations on one exact registration. The projection retains opaque values
/// locally while applying the returned [`FlowDecision`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FlowCommand {
    /// Reserve an opening. Supply an empty flow ID.
    Open(FlowSpec),
    /// Reserve an interval before delivering its input.
    Pull {
        /// First tick.
        start: u64,
        /// Positive number of ticks.
        length: u64,
        /// Inspected input kept at the transport.
        payload: FlowPayload,
    },
    /// Query a result ID before inspecting potentially large output.
    Pending(String),
    /// Retire the given ID before handing off cancellation.
    Cancel(String, FlowCancellation),
    /// Authorize an ordered control message to the processor.
    Signal(FlowPayload),
    /// End the flow, for example after a failed handoff. Cleanup of an
    /// existing flow can proceed during temporary policy contention.
    Close(FlowCloseReason),
    /// Process one recognized inbound message.
    Receive(FlowInput),
}

/// What the projection must do synchronously after a command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FlowDecision {
    /// Send the opening with this fresh ID before any work.
    Opened(String),
    /// Send the interval using this newly reserved pull ID.
    Pulled(String),
    /// Deliver the command or result. A pending query has no side effects.
    Accepted,
    /// Stale, unmatched or already settled work. Do nothing.
    Ignored,
    /// Local refusal. No operation was posted and no credit was consumed.
    Refused,
    /// End once, notify the consumer and send a terminal message if reachable.
    Closed(FlowCloseReason),
}
