use kehto_runtime::{
    create_relay_event_result, create_relay_event_result_with_hints, matches_any_filter,
    matches_filter, relay_event_result_from_carrier, relay_plan_failure_reason,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{event, trace};

#[derive(Deserialize)]
struct Relay {
    filters: Vec<(Value, bool)>,
    groups: Vec<(Vec<usize>, bool)>,
    sidecars: Vec<(Option<Value>, Option<Value>)>,
    hints: Vec<(Vec<String>, Option<Value>)>,
    carriers: Vec<(Value, Option<Value>)>,
    failures: Vec<(String, String)>,
}

#[test]
fn event_prefixes_filter_groups_and_tag_conditions() {
    let cases: Relay = trace("relay");
    let event = json!(event("named"));
    assert!(!cases.filters.is_empty());
    for (filter, expected) in &cases.filters {
        assert_eq!(matches_filter(&event, filter), *expected, "filter {filter}");
    }
    for (indices, expected) in cases.groups {
        let filters: Vec<_> = indices
            .iter()
            .map(|&i| cases.filters[i].0.clone())
            .collect();
        assert_eq!(
            matches_any_filter(&event, &filters),
            expected,
            "{indices:?}"
        );
    }
}

#[test]
fn relay_hints_stay_outside_the_signed_event() {
    let cases: Relay = trace("relay");
    let event = json!(event("named"));
    assert!(!cases.sidecars.is_empty());
    for (input, expected) in cases.sidecars {
        let result = create_relay_event_result(event.clone(), input);
        assert_eq!(result["event"], event);
        assert_eq!(result.get("sidecar"), expected.as_ref());
    }
    for (hints, expected) in cases.hints {
        let result = create_relay_event_result_with_hints(event.clone(), &hints);
        assert_eq!(result["event"], event);
        assert_eq!(result.get("sidecar"), expected.as_ref());
    }
    for (carrier, expected) in cases.carriers {
        assert_eq!(relay_event_result_from_carrier(&carrier), expected);
    }
}

#[test]
fn relay_plan_failures_do_not_leak_internal_errors() {
    let cases: Relay = trace("relay");
    assert!(!cases.failures.is_empty());
    for (message, expected) in cases.failures {
        assert_eq!(relay_plan_failure_reason(&message), expected, "{message}");
    }
}
