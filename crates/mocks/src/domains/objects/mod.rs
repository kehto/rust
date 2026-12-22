//! In-memory object stores for NAP-GIT and NAP-HASHTREE.

mod git;
mod refs;
use crate::{MockOptions, MockRouteContext};
pub use git::*;
pub use refs::*;
use serde_json::Value;

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    if domain == "git" {
        git::initial(state, options);
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    git::handle(c, state);
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    if domain == "git" {
        state["handles"]
            .as_object_mut()
            .expect("Git handle registry")
            .retain(|_, owner| owner["windowId"] != window);
    }
}
