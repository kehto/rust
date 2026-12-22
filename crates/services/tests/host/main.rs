//! Behavioral checks for service composition, filtering and host lifecycle.

mod approval;
mod cache;
mod identity;
mod theme;

use kehto_runtime::ServiceHandler;
use serde_json::Value;

fn dispatch(handler: &mut dyn ServiceHandler, window: &str, message: Value) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.handle_message(window, &message, &mut |value| replies.push(value));
    replies
}
