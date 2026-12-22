//! NAP-GAMEPAD visibility, scheduling and policy.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn subscribe(host: &mut Runtime) -> Value {
    one(host, json!({"type":"gamepad.subscribe"}))
}

#[test]
fn subscriptions_cannot_read_after_permission_denial_revocation_or_unsubscribe() {
    let reads = Arc::new(AtomicUsize::new(0));
    let sampled = reads.clone();
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(move || {
            sampled.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    let mut denied = denied_scope("gamepad:input");
    denied.register_service("gamepad", service);
    assert_eq!(subscribe(&mut denied)["reason"], "blocked");
    poll.refresh();
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let sampled = reads.clone();
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(move || {
            sampled.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    let mut host = runtime();
    host.register_service("gamepad", service);
    assert_eq!(subscribe(&mut host)["focused"], false);
    assert!(
        host.handle_message("one", &json!({"type":"gamepad.unsubscribe"}))
            .is_empty()
    );
    assert!(!poll.should_poll());
    poll.refresh();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    subscribe(&mut host);
    let identity = entry("one").identity();
    host.block(&identity);
    host.unblock(&identity);
    poll.refresh();
    assert!(!poll.should_poll());
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    subscribe(&mut host);
    host.register_session(entry("one"));
    poll.refresh();
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn native_nonfinite_values_are_neutral_and_a_hidden_host_cannot_forward_input() {
    let active = Arc::new(AtomicBool::new(true));
    let visible = active.clone();
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(|| {
            let mut pad = xbox_pad();
            pad.axes = vec![2.0, -4.0, f64::NAN, 0.125];
            pad.timestamp = f64::INFINITY;
            pad.buttons[0].touched = None;
            pad.buttons[1].value = -1.0;
            let disconnected = GamepadPadSample {
                connected: false,
                index: 0,
                ..xbox_pad()
            };
            Ok(vec![Some(disconnected), Some(pad)])
        }),
        get_focused_window: Box::new(|| Some("one".into())),
        is_host_active: Box::new(move || visible.load(Ordering::SeqCst)),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    let mut host = runtime();
    host.register_service("gamepad", service);
    let state = subscribe(&mut host);
    assert!(state["pads"][0].is_null());
    let pad = &state["pads"][1];
    assert_eq!(pad["axes"], json!([1, -1, 0, 0.125]));
    assert_eq!(pad["timestamp"], 0);
    assert_eq!(pad["buttons"][0]["touched"], true);
    assert_eq!(pad["buttons"][1]["value"], 0);
    active.store(false, Ordering::SeqCst);
    poll.refresh();
    let neutral = host.drain_deliveries();
    assert_eq!(neutral[0].message["pads"][1]["axes"], json!([0, 0, 0, 0]));
    assert_eq!(
        neutral[0].message["pads"][1]["buttons"][0]["pressed"],
        false
    );
    assert_eq!(neutral[0].message["focused"], false);
}

#[test]
fn a_newer_refresh_replaces_the_result_of_a_slow_read() {
    let refresh = Arc::new(Mutex::new(None::<GamepadRefresh>));
    let nested = refresh.clone();
    let reads = AtomicUsize::new(0);
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(move || {
            let scheduled = nested.lock().unwrap().take();
            if let Some(newer) = scheduled {
                newer.refresh();
                return Ok(vec![Some(xbox_pad())]);
            }
            if reads.fetch_add(1, Ordering::SeqCst) == 1 {
                return Err(GamepadUnavailableReason::Blocked);
            }
            Ok(Vec::new())
        }),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    let mut host = runtime();
    host.register_service("gamepad", service);
    subscribe(&mut host);
    *refresh.lock().unwrap() = Some(poll.clone());
    poll.refresh();
    let updates = host.drain_deliveries();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].message["reason"], "blocked");
    assert!(!poll.should_poll());
    poll.refresh();
    assert!(poll.should_poll());
    assert_eq!(host.drain_deliveries()[0].message["available"], true);
}

#[test]
fn focus_loss_and_unsubscribe_discard_input_that_is_still_waiting_for_delivery() {
    let owner = Arc::new(AtomicBool::new(false));
    let active = owner.clone();
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(|| Ok(vec![None, Some(xbox_pad())])),
        get_focused_window: Box::new(|| Some("one".into())),
        is_host_active: Box::new(move || active.load(Ordering::SeqCst)),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    let mut host = runtime();
    host.register_service("gamepad", service);
    assert_eq!(subscribe(&mut host)["focused"], false);
    owner.store(true, Ordering::SeqCst);
    poll.refresh();
    owner.store(false, Ordering::SeqCst);
    poll.refresh();
    assert!(host.drain_deliveries().is_empty());
    owner.store(true, Ordering::SeqCst);
    poll.refresh();
    assert!(
        host.handle_message("one", &json!({"type":"gamepad.unsubscribe"}))
            .is_empty()
    );
    assert!(host.drain_deliveries().is_empty());
}
