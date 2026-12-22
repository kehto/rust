//! Test hosts supply the resolved catalog, window bindings and policy decisions.
//! The navigation, intent and catalog mocks share helpers but no mutable state.

mod catalog;
mod invoke;
mod navigation;

pub use catalog::*;
pub use navigation::{MOCK_NAVIGATION_CONVENTIONS, canonical_json};

use super::increment;
use crate::{MockOptions, MockRouteContext, handler::Engine, store::items};
use serde_json::{Value, json};

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    let Some(settings) = options.overrides.get(domain) else {
        return;
    };
    if domain == "navigation" {
        if settings["conventions"].is_array() {
            state["conventions"] = settings["conventions"].clone();
        }
        return;
    }
    if let Some(rows) = settings["napplets"].as_array() {
        state["napplets"] = Value::Array(catalog::installed(rows));
    }
    for key in ["defaults", "windows"] {
        if state.get(key).is_some() && settings[key].is_object() {
            state[key] = settings[key].clone();
        }
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    match c.route {
        "catalog.get" => {
            increment(&mut state["requests"]);
            if c.options
                .overrides
                .get("catalog")
                .is_some_and(|row| row["unavailable"] == true)
            {
                return c.fail("catalog unavailable");
            }
            let snapshot = mock_catalog_snapshot(items(&state["napplets"]), &state["defaults"]);
            c.reply(json!({"snapshot":snapshot}));
        }
        "navigation.report" | "navigation.get" => navigation::handle(c, state),
        _ => invoke::handle(c, state),
    }
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    match domain {
        "intent" => {
            // Accepted deliveries belong to the runtime even if the source closes.
            state["windows"]
                .as_object_mut()
                .expect("window bindings")
                .remove(window);
            state["seen"]
                .as_array_mut()
                .expect("known windows")
                .retain(|id| id != window);
        }
        "navigation" => {
            state["instances"]
                .as_object_mut()
                .expect("navigation histories")
                .remove(window);
        }
        _ => {}
    }
}

pub(crate) fn advance_clock(domain: &str, engine: &mut Engine, _before_ms: u64) {
    if domain == "navigation" {
        navigation::advance_clock(engine);
    }
}
