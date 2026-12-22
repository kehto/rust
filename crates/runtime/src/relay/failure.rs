use std::panic::{AssertUnwindSafe, catch_unwind};

/// A remote planner failed. Transport failures must not look like permission denials.
pub const RELAY_SERVICE_UNAVAILABLE: &str = "relay service unavailable";

pub(super) const INVALID_DESTINATION: &str = "invalid relay destination";
pub(super) const TOO_MANY: &str = "too many relays";

/// Normalize a planner error before sending it across the applet boundary.
///
/// ```
/// use kehto_runtime::{RELAY_SERVICE_UNAVAILABLE, relay_plan_failure_reason};
/// assert_eq!(relay_plan_failure_reason("offline"), RELAY_SERVICE_UNAVAILABLE);
/// assert_eq!(relay_plan_failure_reason("too many relays"), "too many relays");
/// ```
pub fn relay_plan_failure_reason(message: &str) -> &'static str {
    match message {
        INVALID_DESTINATION => INVALID_DESTINATION,
        TOO_MANY => TOO_MANY,
        _ => RELAY_SERVICE_UNAVAILABLE,
    }
}

// A service running in the host process can unwind instead of reporting a
// transport error. Keep its failure on the same path as a lost worker.
pub(super) fn service_call<T>(call: impl FnOnce() -> T) -> Result<T, &'static str> {
    catch_unwind(AssertUnwindSafe(call)).map_err(|_| RELAY_SERVICE_UNAVAILABLE)
}
