//! Behavioral checks for service composition, filtering and host lifecycle.

mod approval;
mod cache;
mod config;
mod identity;
mod keys;
mod media;
mod media_browser;
mod media_workers;
mod notification;
mod notify;
mod theme;
mod wake;

use kehto_runtime::ServiceHandler;
use serde_json::Value;

fn dispatch(handler: &mut dyn ServiceHandler, window: &str, message: Value) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.handle_message(window, &message, &mut |value| replies.push(value));
    replies
}

fn check_web_service(mut service: impl ServiceHandler) {
    let fixtures: Value = serde_json::from_str(include_str!("web-fixtures.json")).unwrap();
    let name = service.descriptor().name;
    let steps = fixtures[&name].as_array().unwrap();
    assert!(!steps.is_empty());
    for step in steps {
        let window = step["window"].as_str().unwrap();
        let request = &step["request"];
        let replies = dispatch(&mut service, window, request.clone());
        assert_eq!(
            replies,
            *step["replies"].as_array().unwrap(),
            "{window}: {request}"
        );
    }
}

#[test]
fn matches_recorded_kehto_web_exchanges() {
    use kehto_services::*;
    check_web_service(create_theme_service(Theme::default()));
    check_web_service(create_identity_service(IdentityServiceOptions::default()));
    check_web_service(create_media_service(MediaServiceOptions::default()));
    check_web_service(create_notify_service(NotifyServiceOptions::default()));
    check_web_service(create_config_service(ConfigServiceOptions::default()));
    check_web_service(create_keys_service(KeysServiceOptions::default()));
}
