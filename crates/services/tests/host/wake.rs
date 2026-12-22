use kehto_runtime::{Runtime, RuntimeAdapter, SessionEntry};
use kehto_services::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[test]
fn callbacks_wake_the_event_loop_and_cancel_on_window_replacement() {
    let count = Arc::new(AtomicUsize::new(0));
    let events = count.clone();
    let media = create_media_service(MediaServiceOptions::default());
    let player = media.handle();
    let view = player.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || {
            // A host may refresh its view as soon as the callback fires.
            drop(view.get_sessions());
            events.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    });
    let config = create_config_service(ConfigServiceOptions::default());
    let settings = config.handle();
    let keys = create_keys_service(KeysServiceOptions::default());
    let input = keys.input();
    let inbox = create_notification_service(NotificationServiceOptions::default());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let approvals = requests.clone();
    let notify = create_notify_service(NotifyServiceOptions {
        request_permission: Some(Box::new(move |request| {
            approvals.lock().unwrap().push(request)
        })),
        ..inbox.notify_options()
    });
    runtime.register_service("config", config);
    runtime.register_service("keys", keys);
    runtime.register_service("media", media);
    runtime.register_service("notify", notify);
    let source = SessionEntry::new("editor", "editor", "a".repeat(64))
        .with_domains(["config", "keys", "media", "notify"]);
    runtime.register_session(source.clone());
    for message in [
        json!({"type":"config.registerSchema","id":"c","schema":{"type":"object","properties":{"size":{"type":"integer"}}}}),
        json!({"type":"config.subscribe"}),
        json!({"type":"keys.registerAction","id":"k","action":{"id":"save","label":"Save","defaultKey":"Ctrl+S"}}),
        json!({"type":"media.session.create","id":"m","owner":"napplet","sessionId":"song","capabilities":["play"]}),
        json!({"type":"notify.send","title":"Sent","id":"n"}),
        json!({"type":"notify.permission.request","id":"p"}),
    ] {
        runtime.handle_message("editor", &message);
    }
    let snapshot = settings.settings("editor").unwrap();
    let controls = player.controls("song").unwrap();
    let notification = inbox.presentation("editor", "shell-1").unwrap();
    let shortcut = HostKeyEvent {
        key: "s".into(),
        ctrl_key: true,
        ..Default::default()
    };
    let wake_count = || count.load(Ordering::SeqCst);
    let before = wake_count();
    assert!(input.key_down(shortcut.clone()));
    assert!(input.key_down(shortcut.clone()));
    assert_eq!(wake_count(), before + 1);
    let key_events = runtime.poll();
    assert_eq!(key_events.len(), 2);
    assert_eq!(key_events[0].message["type"], "keys.action");
    let before = wake_count();
    snapshot.commit(&json!({"size":20})).unwrap();
    snapshot.commit(&json!({"size":22})).unwrap();
    assert_eq!(wake_count(), before + 1);
    assert_eq!(runtime.poll()[1].message["values"]["size"], 22);
    let before = wake_count();
    assert!(player.command("song", MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert_eq!(wake_count(), before + 1);
    assert_eq!(runtime.poll()[0].message["type"], "media.command");
    let before = wake_count();
    assert!(notification.emit(NotifyInteraction::Clicked));
    assert!(requests.lock().unwrap().pop().unwrap().resolve(true));
    assert_eq!(wake_count(), before + 1);
    assert_eq!(runtime.poll().len(), 2);
    runtime.register_session(source);
    let before = wake_count();
    assert!(!input.key_down(shortcut));
    assert!(!notification.emit(NotifyInteraction::Clicked));
    assert!(!controls.command(MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert!(snapshot.commit(&json!({"size":30})).is_err());
    assert_eq!(wake_count(), before);
    assert!(runtime.poll().is_empty());
}
