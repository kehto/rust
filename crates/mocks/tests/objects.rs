//! Compare complete replies and event ordering against the built web mocks.

use kehto_mocks::{MockOptions, create_mock_nap_environment};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

#[test]
fn replay_web_object_scenarios() {
    let source: Value = serde_json::from_str(include_str!("web/objects.json")).unwrap();
    for scenario in source["scenarios"].as_array().unwrap() {
        let domain = scenario["domain"].as_str().unwrap();
        let options = MockOptions::default()
            .with_domains([domain])
            .with_override(domain, scenario["options"].clone());
        let env = create_mock_nap_environment(options);
        let mut service = env.get(domain).unwrap().clone();
        for action in scenario["actions"].as_array().unwrap() {
            let before = service.mock.sent().len();
            if let Some(window) = action["destroy"].as_str() {
                service.on_window_destroyed(window);
            } else if let Some(advance) = action.get("advance") {
                assert_eq!(
                    service.advance_job(advance.as_str()),
                    action["sent"] != json!([])
                );
            } else if let Some(fail) = action["fail"].as_str() {
                assert_eq!(
                    service.fail_job(fail, action["error"].as_str()),
                    action["sent"] != json!([])
                );
            } else if let Some(pick) = action.get("pick") {
                service.set_next_pick(pick.clone());
            } else {
                service.dispatch(action["windowId"].as_str().unwrap(), &action["message"]);
            }
            assert_eq!(
                json!(&service.mock.sent()[before..]),
                action["sent"],
                "{domain} {}",
                action["message"]
            );
        }
    }
}
