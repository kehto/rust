//! Chooser, native read-loop and lifecycle tests for NAP-SERIAL.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn request(id: &str) -> Value {
    let mut open = reference()["serial"][1]["request"].clone();
    open["id"] = json!(id);
    open
}

fn write() -> Value {
    reference()["serial"][2]["request"].clone()
}

#[test]
fn the_chooser_and_the_selected_key_need_separate_grants() {
    for (scope, calls) in [("serial:chooser", 0), ("serial:device:controller", 1)] {
        let mut host = denied_scope(scope);
        let selected = Arc::new(AtomicUsize::new(0));
        let counter = selected.clone();
        let options = SerialServiceOptions {
            select: Some(Box::new(move |_, _, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok("serial:device:controller".into())
            })),
            open: Some(Box::new(|_, _| panic!("unapproved device"))),
            ..serial_options()
        };
        host.register_service("serial", create_serial_service(options));
        assert_eq!(one(&mut host, request("ask"))["error"], "policy denied");
        assert_eq!(selected.load(Ordering::SeqCst), calls);
    }
}

#[test]
fn invalid_scopes_and_cancelled_choosers_cannot_authorize_an_open() {
    let mut host = runtime();
    for (index, scope) in [
        "ble:device:meter".to_owned(),
        "serial:device:x:y".into(),
        format!("serial:device:{}", "a".repeat(257)),
        "serial:device:".into(),
        "serial:device:cancel".into(),
    ]
    .into_iter()
    .enumerate()
    {
        host.register_service(
            "serial",
            create_serial_service(SerialServiceOptions {
                select: Some(Box::new(move |_, _, signal| {
                    if scope.ends_with("cancel") {
                        signal.cancel();
                    }
                    Ok(scope.clone())
                })),
                open: Some(Box::new(|_, _| panic!("invalid selection"))),
                ..serial_options()
            }),
        );
        let response = one(&mut host, request(&format!("open-{index}")));
        assert_eq!(response["error"], "policy denied");
    }
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            select: Some(Box::new(|_, _, _| Err(DeviceError::USER_CANCELLED))),
            ..serial_options()
        }),
    );
    assert_eq!(
        one(&mut host, request("dismiss"))["error"],
        "user cancelled"
    );
}

#[test]
fn close_or_native_disconnect_is_terminal_and_a_reopened_id_has_a_new_owner() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let captured = contexts.clone();
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let closed = reasons.clone();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(move |_, ctx| {
                captured.lock().unwrap().push(ctx.clone());
                Ok(serial_session())
            })),
            write: Some(Box::new(|_, _, _| Ok(()))),
            close: Some(Box::new(move |id, reason, ctx| {
                assert_eq!(id, "serial-1");
                assert!(!ctx.active());
                closed.lock().unwrap().push(reason.unwrap().to_owned());
                Ok(())
            })),
            ..serial_options()
        }),
    );
    let response = one(&mut host, request("first"));
    assert_eq!(response["session"]["id"], "serial-1");
    assert!(!response.to_string().contains("serial:device:"));
    let first = contexts.lock().unwrap()[0].clone();
    assert!(first.emit_state(DeviceState::Open));
    assert!(first.emit_data(b"OK\n"));
    assert!(!first.emit_data(&vec![0; MAX_DEVICE_BYTES + 1]));
    assert!(first.emit_closed(Some("port unavailable")));
    assert!(!first.emit_closed(None));
    let events = host.drain_deliveries();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].message["event"]["state"], "open");
    assert_eq!(
        events[1].message["event"],
        json!({"sessionId":"serial-1","type":"data","data":[79,75,10]})
    );
    assert_eq!(events[2].message["event"]["reason"], "port unavailable");
    assert_eq!(one(&mut host, write())["error"], "session not found");
    one(&mut host, request("second"));
    assert!(!first.emit_data(b"stale"));
    let second = contexts.lock().unwrap()[1].clone();
    let close = reference()["serial"][5]["request"].clone();
    let mut invalid = close.clone();
    invalid["id"] = json!("invalid");
    invalid["reason"] = json!(5);
    assert_eq!(one(&mut host, invalid)["error"], "invalid data");
    assert!(second.active());
    assert!(one(&mut host, close).get("error").is_none());
    assert!(!second.active());
    assert!(!second.emit_data(b"stale"));
    assert_eq!(*reasons.lock().unwrap(), ["done"]);
}

#[test]
fn refusing_an_open_discards_early_data_and_retires_only_the_new_backend() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let captured = contexts.clone();
    let closed = Arc::new(AtomicUsize::new(0));
    let cleanup = closed.clone();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(move |_, ctx| {
                let mut list = captured.lock().unwrap();
                list.push(ctx.clone());
                if list.len() == 1 {
                    return Ok(serial_session());
                }
                assert!(ctx.emit_data(b"rejected"));
                if list.len() == 2 {
                    return Err(DeviceError::OPEN_FAILED);
                }
                Ok(serial_session())
            })),
            close: Some(Box::new(move |_, reason, _| {
                if reason == Some("policy denied") {
                    cleanup.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            })),
            ..serial_options()
        }),
    );
    one(&mut host, request("first"));
    assert_eq!(one(&mut host, request("error"))["error"], "open failed");
    assert_eq!(
        one(&mut host, request("collision"))["error"],
        "policy denied"
    );
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    let list = contexts.lock().unwrap();
    assert!(list[0].active());
    assert!(!list[1].active());
    assert!(!list[2].active());
}

#[test]
fn the_early_event_buffer_is_bounded_and_always_retains_a_terminal_disconnect() {
    let mut host = runtime();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(|_, ctx| {
                for i in 0..32 {
                    assert!(ctx.emit_data(&[i]));
                }
                assert!(!ctx.emit_data(&[32]));
                assert!(ctx.emit_closed(None));
                Ok(serial_session())
            })),
            write: Some(Box::new(|_, _, _| panic!("disconnected"))),
            ..serial_options()
        }),
    );
    let replies = host.handle_message("one", &request("early"));
    assert_eq!(replies.len(), 34);
    assert_eq!(replies[0].message["type"], "serial.open.result");
    assert_eq!(replies[32].message["event"]["data"], json!([31]));
    assert_eq!(replies[33].message["event"]["type"], "closed");
    assert_eq!(one(&mut host, write())["error"], "session not found");
}

#[test]
fn revocation_and_window_replacement_always_release_native_resources() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let captured = contexts.clone();
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let closed = reasons.clone();
    let retired = Arc::new(Mutex::new(Vec::new()));
    let destroyed = retired.clone();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(move |_, ctx| {
                captured.lock().unwrap().push(ctx.clone());
                Ok(serial_session())
            })),
            close: Some(Box::new(move |_, reason, ctx| {
                assert!(ctx.signal.aborted());
                closed.lock().unwrap().push(reason.unwrap().to_owned());
                Ok(())
            })),
            destroy_window: Some(Box::new(move |window| {
                destroyed.lock().unwrap().push(window.to_owned())
            })),
            ..serial_options()
        }),
    );
    let identity = entry("one").identity();
    one(&mut host, request("block"));
    assert!(host.grant(&identity, "relay:read"));
    assert!(host.revoke(&identity, "relay:read"));
    assert!(contexts.lock().unwrap()[0].active());
    host.block(&identity);
    host.unblock(&identity);
    one(&mut host, request("replace"));
    host.register_session(entry("one"));
    one(&mut host, request("detach"));
    host.unregister_service("serial");
    assert_eq!(
        *reasons.lock().unwrap(),
        ["policy denied", "window destroyed", "window destroyed"]
    );
    assert_eq!(*retired.lock().unwrap(), ["one", "one"]);
    assert!(
        contexts
            .lock()
            .unwrap()
            .iter()
            .all(|ctx| !ctx.emit_data(b"late"))
    );
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn malformed_operations_and_native_close_failures_do_not_keep_a_session_alive() {
    let mut host = runtime();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            write: Some(Box::new(|_, _, _| panic!("missing bytes"))),
            close: Some(Box::new(|_, _, _| Err(DeviceError::PORT_UNAVAILABLE))),
            ..serial_options()
        }),
    );
    one(&mut host, request("open"));
    for (body, error) in [
        (
            json!({"type":"serial.write","id":"missing-session","data":[1]}),
            "session not found",
        ),
        (
            json!({"type":"serial.write","id":"missing-bytes","sessionId":"serial-1"}),
            "invalid data",
        ),
        (
            json!({"type":"serial.close","id":"disconnect","sessionId":"serial-1"}),
            "port unavailable",
        ),
        (write(), "session not found"),
    ] {
        assert_eq!(one(&mut host, body)["error"], error);
    }
}

#[test]
fn closing_another_windows_port_never_reaches_the_native_close_hook() {
    // The Rust host checks ownership even if the native backend only uses
    // globally named sessions. NAP-SERIAL requires window-scoped access.
    let mut host = runtime();
    let closed = Arc::new(AtomicUsize::new(0));
    let calls = closed.clone();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            close: Some(Box::new(move |_, _, ctx| {
                assert_eq!(ctx.window_id, "one");
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })),
            ..serial_options()
        }),
    );
    one(&mut host, request("open"));
    let close = reference()["serial"][5]["request"].clone();
    let wrong = host.handle_message("two", &close);
    assert_eq!(wrong[0].message["error"], "session not found");
    assert_eq!(closed.load(Ordering::SeqCst), 0);
    one(&mut host, close);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}
