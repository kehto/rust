use super::dispatch;
use kehto_runtime::ServiceHandler;
use kehto_services::{Theme, ThemeServiceOptions, create_theme_service};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[test]
fn fallback_and_full_snapshots_match_web_colors() {
    let partial = json!({"colors":{"background":"#ffffff"}});
    let mut service = create_theme_service(Theme::from_snapshot(partial));
    assert_eq!(service.descriptor().name, "theme");
    assert_eq!(
        dispatch(
            &mut service,
            "win-test-1",
            json!({"type":"theme.get","id":"corr-1"})
        ),
        [json!({"type":"theme.get.result","id":"corr-1","theme":{
            "colors":{"background":"#0a0a0a","text":"#e0e0e0","primary":"#7aa2f7"}}})]
    );
    for op in [
        "theme.changed",
        "theme.subscribe",
        "theme.unsubscribe",
        "theme.doesNotExist",
    ] {
        assert!(dispatch(&mut service, "win-test-1", json!({"type":op})).is_empty());
    }
    let full = json!({
        "colors":{"background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"},
        "fonts":{"body":{"name":"Inter","url":"https://example.com/inter.woff2"}},
        "background":{"url":"https://example.com/bg.jpg","mode":"cover","mime":"image/jpeg"},
        "title":"MK Dark Theme"
    });
    let clone = service.clone();
    assert_eq!(
        clone.publish_theme(Theme::from_snapshot(full.clone())),
        json!({"type":"theme.changed","theme":full})
    );
    assert_eq!(json!(service.get_current_theme()), full);
    service.on_unregistered();
}

#[test]
fn host_broadcaster_receives_one_push_and_owns_delivery() {
    let pushes = Arc::new(Mutex::new(Vec::<Value>::new()));
    let output = pushes.clone();
    let service = create_theme_service(ThemeServiceOptions {
        on_broadcast: Some(Arc::new(move |message| {
            output.lock().unwrap().push(message.clone())
        })),
        ..Default::default()
    });
    let push = service.publish_theme(Theme::new("#ffffff", "#000000", "#ff00ff"));
    assert_eq!(*pushes.lock().unwrap(), [push]);
}
