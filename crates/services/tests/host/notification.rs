use super::dispatch;
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn bounded_history_scopes_rows_and_only_reports_state_changes() {
    let changes = Arc::new(Mutex::new(Vec::new()));
    let output = changes.clone();
    let inbox = create_notification_service(NotificationServiceOptions {
        max_per_window: 2,
        on_change: Some(Arc::new(move |rows| {
            output.lock().unwrap().push(rows.len())
        })),
    });
    let old = inbox.create("one", "old", "body");
    let other = inbox.create("two", &"🌙".repeat(130), &"x".repeat(4100));
    assert_eq!(other.title, "🌙".repeat(128));
    assert_eq!(other.body.len(), 4096);
    assert!(!inbox.mark_read("one", &other.id));
    assert!(inbox.mark_read("two", &other.id));
    assert!(!inbox.mark_read("two", &other.id));
    assert!(inbox.list("two")[0].read);
    let first = inbox.create("one", "First", "");
    let second = inbox.create("one", "Second", "");
    assert_eq!(inbox.list("one"), [first.clone(), second]);
    assert!(inbox.presentation("one", &first.id).is_none());
    assert!(!inbox.dismiss("one", &old.id));
    assert!(!inbox.dismiss("foreign", &first.id));
    assert!(inbox.dismiss("one", &first.id));
    assert!(inbox.dismiss("two", &other.id));
    inbox.on_window_destroyed("one");
    inbox.on_window_destroyed("one");
    assert_eq!(*changes.lock().unwrap(), [1, 2, 2, 3, 3, 2, 1, 0]);
    assert_eq!(NotificationServiceOptions::default().max_per_window, 100);
}

#[test]
fn canonical_presentations_and_evictions_flow_through_the_host_registry() {
    let inbox = create_notification_service(NotificationServiceOptions {
        max_per_window: 1,
        ..Default::default()
    });
    let mut handler = create_notify_service(inbox.notify_options());
    let send = json!({"type":"notify.send","title":"Alert","id":"n"});
    dispatch(&mut handler, "chat", send.clone());
    let initial = inbox.presentation("chat", "shell-1").unwrap();
    dispatch(&mut handler, "chat", send.clone());
    assert!(inbox.dismiss("chat", "shell-2"));
    let mut raised = Vec::new();
    handler.drain_messages(&mut |_, message| raised.push(message));
    assert_eq!(
        raised,
        [
            json!({"type":"notify.dismissed","notificationId":"shell-1","reason":"replaced"}),
            json!({"type":"notify.dismissed","notificationId":"shell-2","reason":"user"}),
        ]
    );
    assert!(initial.signal().aborted());
    dispatch(&mut handler, "chat", send);
    handler.on_window_destroyed("chat");
    assert!(inbox.list("chat").is_empty());
    handler.drain_messages(&mut |_, _| panic!("stale dismissal"));
}
