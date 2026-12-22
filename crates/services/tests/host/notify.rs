use super::{approval::scoped_runtime, dispatch};
use kehto_runtime::{PermissionRequirement, ServiceHandler};
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn request() -> Value {
    json!({"type":"notify.send","id":"n1","title":"New message","body":"Hi",
      "channel":"messages","icon":"chat_1","priority":"high","hidden":true,
      "actions":[{"id":"open","label":"Open","extra":"untrusted"}]})
}

fn prompt() -> Value {
    json!({"type":"notify.permission.request","id":"p1","channel":"messages"})
}

fn dismiss(id: &str) -> Value {
    json!({"type":"notify.dismiss","notificationId":id})
}

fn drain(service: &mut NotifyService) -> Vec<(String, Value)> {
    let mut pushes = Vec::new();
    service.drain_messages(&mut |window, reply| pushes.push((window.into(), reply)));
    pushes
}

#[test]
fn interactions_are_scoped_to_the_presentation_and_dismissal_is_terminal() {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let output = shown.clone();
    let closed = Arc::new(Mutex::new(Vec::new()));
    let lifecycle = closed.clone();
    let destruction = closed.clone();
    let mut service = create_notify_service(NotifyServiceOptions {
        controls: Some(vec![
            NotifyControl::Toasts,
            NotifyControl::Actions,
            NotifyControl::System,
        ]),
        present: Some(Box::new(move |notification| {
            output.lock().unwrap().push(notification);
            Ok(())
        })),
        dismiss: Some(Box::new(move |window, id| {
            lifecycle
                .lock()
                .unwrap()
                .push(format!("dismiss {window} {id}"));
            Ok(())
        })),
        destroy_window: Some(Box::new(move |window| {
            destruction
                .lock()
                .unwrap()
                .push(format!("destroy {window}"));
            Ok(())
        })),
        ..Default::default()
    });
    for kind in [
        "notify.clicked",
        "notify.action",
        "notify.dismissed",
        "notify.create",
        "notify.list",
        "notify.read",
        "notify.registerChannel",
    ] {
        assert!(dispatch(&mut service, "chat", json!({"type":kind})).is_empty());
    }
    let responses = dispatch(&mut service, "chat", request());
    assert_eq!(
        responses,
        [
            json!({"type":"notify.controls","controls":["toasts","actions","system"]}),
            json!({"type":"notify.send.result","id":"n1","notificationId":"shell-1"})
        ]
    );
    assert_eq!(dispatch(&mut service, "chat", request()).len(), 1);
    let initial = shown.lock().unwrap()[0].clone();
    assert_eq!(initial.window_id(), "chat");
    assert_eq!(initial.notification_id(), "shell-1");
    assert!(json!(initial.message.as_ref()).get("hidden").is_none());
    assert_eq!(
        json!(initial.message.as_ref())["actions"][0],
        json!({"id":"open","label":"Open"})
    );
    dispatch(&mut service, "other", dismiss("shell-1"));
    assert!(closed.lock().unwrap().is_empty());
    assert!(!initial.emit(NotifyInteraction::Action("undeclared".into())));
    assert!(initial.emit(NotifyInteraction::Clicked));
    assert!(initial.emit(NotifyInteraction::Action("open".into())));
    assert!(initial.emit(NotifyInteraction::Dismissed(Some(
        NotifyDismissReason::Timeout
    ))));
    assert_eq!(
        drain(&mut service),
        [
            (
                "chat".into(),
                json!({"type":"notify.clicked","notificationId":"shell-1"})
            ),
            (
                "chat".into(),
                json!({"type":"notify.action","notificationId":"shell-1","actionId":"open"})
            ),
            (
                "chat".into(),
                json!({"type":"notify.dismissed","notificationId":"shell-1","reason":"timeout"})
            ),
        ]
    );
    assert!(!initial.emit(NotifyInteraction::Clicked));
    dispatch(&mut service, "chat", dismiss("shell-1"));
    let second = shown.lock().unwrap()[1].clone();
    assert!(second.emit(NotifyInteraction::Clicked));
    dispatch(&mut service, "chat", dismiss("shell-2"));
    assert!(drain(&mut service).is_empty());
    dispatch(&mut service, "chat", request());
    service.on_capability_revoked("chat", Some("notify:send"));
    service.on_window_destroyed("chat");
    assert!(shown.lock().unwrap()[2].signal().aborted());
    service.on_unregistered();
    assert_eq!(
        *closed.lock().unwrap(),
        [
            "dismiss chat shell-2",
            "dismiss chat shell-3",
            "destroy chat",
            "destroy other"
        ]
    );
}

#[test]
fn controls_and_warning_appear_only_at_the_correct_lifetime_boundaries() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let warnings = log.clone();
    let effects = Arc::new(Mutex::new(Vec::new()));
    let badges = effects.clone();
    let channels = effects.clone();
    let mut service = create_notify_service(NotifyServiceOptions {
        controls: Some(vec![NotifyControl::Badges, NotifyControl::Channels]),
        legacy_warning: LegacyWarning::new()
            .with_sink(move |line| warnings.lock().unwrap().push(line.to_owned())),
        set_badge: Some(Box::new(move |owner, count| {
            badges.lock().unwrap().push(json!([owner, count]));
            Ok(())
        })),
        register_channel: Some(Box::new(move |owner, channel| {
            channels.lock().unwrap().push(json!([owner, channel]));
            Ok(())
        })),
        ..Default::default()
    });
    let bad = json!({"type":"notify.badge","count":-1});
    let controls = json!({"type":"notify.controls","controls":["badges","channels"]});
    assert_eq!(
        dispatch(&mut service, "chat", bad.clone()),
        std::slice::from_ref(&controls)
    );
    assert!(dispatch(&mut service, "chat", bad.clone()).is_empty());
    for count in [
        json!(-1),
        json!(0.5),
        json!("5"),
        json!(9_007_199_254_740_992_u64),
    ] {
        dispatch(
            &mut service,
            "chat",
            json!({"type":"notify.badge","count":count}),
        );
    }
    let channel = json!({"type":"notify.channel.register","channelId":"chat","label":"Chat","description":"Private messages","defaultPriority":"low","extra":"drop"});
    for (field, value) in [
        ("channelId", json!("a".repeat(129))),
        ("label", json!("x".repeat(257))),
        ("description", json!("x".repeat(4097))),
        ("defaultPriority", json!("other")),
        ("description", Value::Null),
    ] {
        let mut invalid = channel.clone();
        invalid[field] = value;
        dispatch(&mut service, "chat", invalid);
    }
    assert!(log.lock().unwrap().is_empty());
    dispatch(
        &mut service,
        "chat",
        json!({"type":"notify.badge","count":20000}),
    );
    dispatch(&mut service, "chat", channel);
    assert_eq!(
        *effects.lock().unwrap(),
        [
            json!(["chat", 9999]),
            json!(["chat",{"channelId":"chat","label":"Chat","description":"Private messages","defaultPriority":"low"}])
        ]
    );
    service.on_window_destroyed("chat");
    assert_eq!(dispatch(&mut service, "chat", bad), [controls]);
    let warnings = log.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    for expected in [
        "[FW-NOTIFY-LEGACY-001]",
        "RuntimeAdapter.permissions",
        "once per service instance",
    ] {
        assert!(warnings[0].contains(expected));
    }
}

#[test]
fn malformed_payloads_are_rejected_before_authorization_and_os_calls() {
    let mut service = create_notify_service(NotifyServiceOptions {
        legacy_warning: LegacyWarning::new().with_sink(|_| panic!("warning before effect")),
        present: Some(Box::new(|_| panic!("invalid presentation"))),
        ..Default::default()
    });
    for (field, value) in [
        ("id", json!(6)),
        ("id", json!("a".repeat(129))),
        ("title", json!("👋".repeat(129))),
        ("body", Value::Null),
        ("icon", json!("")),
        ("icon", json!("folder/icon")),
        ("body", json!("x".repeat(4097))),
        ("channel", json!("x".repeat(129))),
        ("priority", json!("critical")),
        ("actions", json!(vec![json!({"id":"a","label":"A"}); 4])),
        ("actions", json!([{"id":"a","label":"a".repeat(257)}])),
        ("actions", json!([{"id":"x".repeat(129),"label":"A"}])),
    ] {
        let mut msg = request();
        msg[field] = value;
        let result = dispatch(&mut service, "chat", msg);
        assert_eq!(result[0]["error"], "invalid notification");
    }
}

#[test]
fn permission_prompts_can_finish_later_and_do_not_survive_their_source() {
    let outstanding = Arc::new(Mutex::new(Vec::new()));
    let prompts = outstanding.clone();
    let mut service = create_notify_service(NotifyServiceOptions {
        request_permission: Some(Box::new(move |permission| {
            prompts.lock().unwrap().push(permission)
        })),
        ..Default::default()
    });
    let mut invalid = prompt();
    invalid["channel"] = Value::Null;
    assert_eq!(dispatch(&mut service, "chat", invalid)[0]["granted"], false);
    assert!(dispatch(&mut service, "chat", prompt()).is_empty());
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        dispatch(&mut service, "chat", request())[0]["error"],
        "notification presentation unavailable"
    );
    let permission = outstanding.lock().unwrap().pop().unwrap();
    assert_eq!(permission.channel.as_deref(), Some("messages"));
    assert_eq!(permission.window_id, "chat");
    assert!(permission.resolve(true));
    assert_eq!(
        drain(&mut service),
        [(
            "chat".into(),
            json!({"type":"notify.permission.result","id":"p1","granted":true})
        )]
    );
    dispatch(&mut service, "chat", prompt());
    dispatch(&mut service, "other", prompt());
    service.on_capability_revoked("chat", Some("notify:channel"));
    let other = outstanding.lock().unwrap().pop().unwrap();
    assert!(!outstanding.lock().unwrap().pop().unwrap().resolve(true));
    drop(other);
    assert_eq!(drain(&mut service)[0].1["granted"], false);
    dispatch(&mut service, "chat", prompt());
    let last = outstanding.lock().unwrap().pop().unwrap();
    last.signal.cancel();
    assert!(drain(&mut service).is_empty());
    service.on_capability_revoked("other", Some("state:read"));
}

#[test]
fn system_errors_and_duplicate_ids_do_not_replace_live_notifications() {
    let errors = Arc::new(Mutex::new(Vec::new()));
    let log = errors.clone();
    let mut first = true;
    let mut service = create_notify_service(NotifyServiceOptions {
        generate_id: Some(Box::new(|| "os-1".into())),
        present: Some(Box::new(move |_| {
            if std::mem::take(&mut first) {
                Err("system unavailable".into())
            } else {
                Ok(())
            }
        })),
        dismiss: Some(Box::new(|_, _| Err("native close failed".into()))),
        on_error: Some(Box::new(move |error| log.lock().unwrap().push(error))),
        request_permission: Some(Box::new(|prompt| {
            prompt.resolve(false);
        })),
        ..Default::default()
    });
    assert_eq!(
        dispatch(&mut service, "chat", prompt())[0]["granted"],
        false
    );
    assert_eq!(
        dispatch(&mut service, "chat", request())[0]["error"],
        "system unavailable"
    );
    assert_eq!(*errors.lock().unwrap(), ["native close failed"]);
    assert_eq!(
        dispatch(&mut service, "chat", request())[0]["notificationId"],
        "os-1"
    );
    assert_eq!(
        dispatch(&mut service, "chat", request())[0]["error"],
        "invalid notification ID"
    );
    service.on_window_destroyed("chat");
    assert_eq!(errors.lock().unwrap().len(), 2);
}

#[test]
fn scoped_runtime_authorizes_and_rechecks_async_effects() {
    for granted in [true, false] {
        let outstanding = Arc::new(Mutex::new(None));
        let prompts = outstanding.clone();
        let mut runtime = scoped_runtime(&["notify"], granted);
        runtime.register_service(
            "notify",
            create_notify_service(NotifyServiceOptions {
                present: Some(Box::new(move |notification| {
                    assert!(granted);
                    assert!(notification.emit(NotifyInteraction::Clicked));
                    Ok(())
                })),
                request_permission: Some(Box::new(move |request| {
                    *prompts.lock().unwrap() = Some(request)
                })),
                legacy_warning: LegacyWarning::new()
                    .with_sink(|_| panic!("scoped authorization emitted a warning")),
                ..Default::default()
            }),
        );
        let sent = runtime.handle_message("editor", &request());
        let reply = runtime.handle_message("editor", &prompt());
        if granted {
            assert_eq!(sent[0].message["notificationId"], "shell-1");
            assert_eq!(sent[1].message["type"], "notify.clicked");
            assert!(reply.is_empty());
            assert!(outstanding.lock().unwrap().take().unwrap().resolve(true));
            assert_eq!(runtime.poll()[0].message["granted"], true);
        } else {
            assert_eq!(sent[0].message["error"], "permission denied");
            assert_eq!(reply[0].message["granted"], false);
            assert!(outstanding.lock().unwrap().is_none());
        }
    }
}

#[test]
fn saturated_approval_queues_report_rate_limits_without_presenting() {
    let mut runtime = scoped_runtime(&["notify"], true);
    runtime.register_service(
        "notify",
        create_notify_service(NotifyServiceOptions {
            present: Some(Box::new(|_| panic!("queue saturated"))),
            ..Default::default()
        }),
    );
    let tickets = runtime
        .with_permissions(|permissions| {
            (0..64)
                .map(|_| {
                    permissions
                        .begin_approval(
                            "editor",
                            "notify.send",
                            &[PermissionRequirement::interface("notify")],
                        )
                        .unwrap()
                })
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(tickets.len(), 64);
    assert_eq!(
        runtime.handle_message("editor", &request())[0].message["error"],
        "rate limited"
    );
}
