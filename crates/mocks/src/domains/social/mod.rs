//! Mock social actions use the environment's shared event store. Direct
//! messages live in a separate fixture history and never enter that store.

use crate::{MockRouteContext, store::text};
use serde_json::{Value, json};

mod common;
mod dm;
mod lists;
mod nip19;

pub use common::parse_common_profile;
pub(crate) use dm::{destroy, initial};

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route.starts_with("dm.") {
        dm::handle(c, state);
    } else if c.route.starts_with("lists.") {
        c.reply(lists::handle(c, state).unwrap_or_else(|error| error));
    } else {
        c.reply(common::handle(c, state).unwrap_or_else(|error| json!({"ok":false,"error":error})));
    }
}

fn publish(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    kind: u64,
    tags: Vec<Value>,
    content: &str,
) -> Value {
    let template = json!({"kind":kind,"tags":tags,"content":content});
    let event = c.store.publish(&template, text(&state["user"]));
    state["published"]
        .as_array_mut()
        .expect("published events")
        .push(event.clone());
    event
}

fn result(event: &Value) -> Value {
    json!({"ok":true,"eventId":event["id"],"event":event})
}
