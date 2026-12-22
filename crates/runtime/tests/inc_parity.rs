//! Replay messages captured by `inc-web.mjs` from @kehto/runtime at cce65053.

use kehto_runtime::{IncDelivery, SessionEntry, SessionRegistry, create_inc_runtime};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Trace {
    sessions: Vec<(String, String, String)>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    window: String,
    message: Value,
    deliveries: Vec<IncDelivery>,
}

#[test]
fn inc_envelopes_match_web_in_wire_order() {
    let trace: Trace = serde_json::from_str(include_str!("inc-web.json")).unwrap();
    let mut sessions = SessionRegistry::default();
    for (window, tag, hash) in trace.sessions {
        sessions.register(SessionEntry::new(window, tag, hash));
    }
    let mut ids = (1_u128..).map(u128::to_be_bytes);
    let mut inc = create_inc_runtime().with_id_source(move || ids.next());
    assert_eq!(trace.steps.len(), 24);
    for step in trace.steps {
        let deliveries = inc.handle_message(&step.window, &step.message, &sessions, &|_, _| true);
        assert_eq!(
            deliveries, step.deliveries,
            "window {} sent {}",
            step.window, step.message
        );
    }
}
