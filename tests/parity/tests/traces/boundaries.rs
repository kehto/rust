//! Host APIs whose web entry points have a different Rust shape.

use super::{trace, verified};
use kehto_mocks::{MockOptions, create_mock_relay_service};
use kehto_runtime::{
    ServiceHandler, SessionEntry, create_session_registry, is_relay_planning_service_handler,
};
use kehto_services::{Theme, create_theme_service};
use kehto_shell::{assert_napplet_has_no_frame, assert_napplet_has_no_resource_hint};
use serde_json::{Value, json};

#[test]
fn canonical_session_factory_tracks_ambiguous_names_and_independent_instances() {
    let changes: Vec<Value> = trace("registry");
    let named = verified("named");
    let root = verified("root");
    let mut registry = create_session_registry();
    for step in changes {
        if let Some(window) = step["register"].as_str() {
            let artifact = verified(step["artifact"].as_str().unwrap());
            registry.register(
                SessionEntry::new(window, artifact.d_tag(), artifact.artifact_hash())
                    .with_manifest_key(artifact.catalog_id())
                    .with_instance_id(format!("guid-{window}")),
            );
        } else if let Some(window) = step["unregister"].as_str() {
            registry.unregister(window);
        } else {
            assert_eq!(step["clear"], true);
            registry.clear();
        }
        assert_eq!(
            registry.get_window_id_by_d_tag(named.d_tag()),
            step["named"].as_str()
        );
        assert_eq!(
            registry.get_window_id_by_d_tag(root.d_tag()),
            step["root"].as_str()
        );
        assert_eq!(registry.get_window_id(""), step["latest"].as_str());
        let expected = step["entries"].as_array().unwrap();
        let entries = registry.get_all_entries();
        assert_eq!(entries.len(), expected.len());
        for (entry, recorded) in entries.into_iter().zip(expected) {
            let window = &entry.window_id;
            assert_eq!(window, &recorded["windowId"]);
            assert_eq!(registry.get_pubkey(window), recorded["pubkey"].as_str());
            // NIP-5D sessions have an empty key. The web key-based lookup
            // misses them even though the window entry has its stable ID.
            assert_eq!(recorded.get("instanceByKey"), Some(&Value::Null));
            assert_eq!(
                registry.get_instance_id(window),
                recorded["instance"].as_str()
            );
            assert_eq!(entry.instance_id, recorded["instance"]);
        }
    }
}

#[test]
fn optional_planning_matches_the_web_guard_and_the_plan_it_selects() {
    let recorded: Value = trace("planners");
    let mut relay = create_mock_relay_service(MockOptions::default());
    let mut theme = create_theme_service(Theme::default());
    let services: [(&str, &mut dyn ServiceHandler); 2] =
        [("relay", &mut relay), ("theme", &mut theme)];
    for (name, handler) in services {
        let message = &recorded["message"];
        let planning = is_relay_planning_service_handler(handler);
        let plan = handler.relay_planner().map(|planner| {
            assert!(
                planner
                    .plan_relay_operation_async("main", message)
                    .is_none()
            );
            planner.plan_relay_operation("main", message).unwrap()
        });
        assert_eq!(planning, plan.is_some());
        assert_eq!(recorded[name], json!({"planning": planning, "plan": plan}));
    }
    assert!(relay.mock.sent().is_empty());
    assert_eq!(relay.mock.calls(), 0);
}

#[test]
fn fixed_realm_protections_match_both_web_defaults() {
    let recorded: Value = trace("realm");
    assert_eq!(
        recorded["defaults"],
        json!({"nestedContextLock":true, "resourceHintLock":true})
    );
    for sample in recorded["documents"].as_array().unwrap() {
        let html = sample["html"].as_str().unwrap();
        assert_eq!(sample["frame"], assert_napplet_has_no_frame(html).is_err());
        assert_eq!(
            sample["hint"],
            assert_napplet_has_no_resource_hint(html).is_err()
        );
    }
}
