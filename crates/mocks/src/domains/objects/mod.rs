//! In-memory object stores for NAP-GIT and NAP-HASHTREE.

mod git;
mod hashtree;
pub(crate) use hashtree::advance_clock;
mod refs;
use crate::{MockOptions, MockRouteContext};
pub use git::*;
pub use refs::*;
use serde_json::Value;

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    if domain == "git" {
        git::initial(state, options);
    } else {
        hashtree::initial(state);
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route.starts_with("git.") {
        git::handle(c, state);
    } else {
        hashtree::handle(c, state);
    }
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    if domain == "git" {
        state["handles"]
            .as_object_mut()
            .expect("Git handle registry")
            .retain(|_, owner| owner["windowId"] != window);
    } else {
        hashtree::destroy(state, window);
    }
}
