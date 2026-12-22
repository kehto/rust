//! Input must stay silent until the runtime approves a controller subscription.

use kehto_runtime::ServiceHandler;
use kehto_services::{
    BrowserGamepadHost, GamepadSample, GamepadServiceOptions, GamepadUnavailableReason,
    browser_gamepad_options, create_gamepad_service,
};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn no_unbound_reads_and_subscription_budget_only_charges_valid_subscriptions() {
    let now = Arc::new(AtomicU64::new(10));
    let clock = now.clone();
    let mut handler = create_gamepad_service(GamepadServiceOptions {
        now: Box::new(move || clock.load(Ordering::Relaxed)),
        read_gamepads: Box::new(|| panic!("read before approval")),
        ..Default::default()
    });
    let refresh = handler.refresh_handle();
    assert_eq!(handler.descriptor().name, "gamepad");
    handler.refresh();
    assert!(!refresh.should_poll());
    for input in [
        json!({"type":"gamepad.subscribe","id":"x"}),
        json!({"type":"gamepad.state"}),
        json!({"type":"gamepad.unsubscribe"}),
        json!([]),
    ] {
        handler.handle_message("one", &input, &mut |_| panic!("unexpected reply"));
    }
    let request = json!({"type":"gamepad.subscribe"});
    let mut sent = vec![];
    for _ in 0..40 {
        handler.handle_message("one", &request, &mut |v| sent.push(v));
    }
    assert_eq!(sent.len(), 32);
    assert_eq!(
        sent[0],
        json!({
            "type":"gamepad.state","available":false,"focused":false,"pads":[],"reason":"unavailable"
        })
    );
    for time in [1010, 900] {
        now.store(time, Ordering::Relaxed);
        handler.handle_message("one", &request, &mut |v| sent.push(v));
    }
    assert_eq!(sent.len(), 34);
    handler.on_capability_revoked("one", Some("relay:read"));
    handler.on_capability_revoked("one", None);
    handler.on_unregistered();
    handler.handle_message("one", &request, &mut |_| panic!("reply after detach"));
    refresh.refresh();
    assert!(!refresh.should_poll());
}

struct Browser;

impl BrowserGamepadHost for Browser {
    type Frame = u32;
    fn read_gamepads(&self) -> GamepadSample {
        Err(GamepadUnavailableReason::Blocked)
    }
    fn focused_frame(&self) -> Option<u32> {
        Some(17)
    }
    fn is_host_active(&self) -> bool {
        true
    }
}

#[test]
fn browser_adapter_resolves_only_embedders_registered_frame() {
    let defaults = GamepadServiceOptions::default();
    assert!(matches!(
        (defaults.read_gamepads)(),
        Err(GamepadUnavailableReason::Unavailable)
    ));
    assert_eq!((defaults.get_focused_window)(), None);
    assert!(!(defaults.is_host_active)());
    let first = (defaults.now)();
    assert!(first <= (defaults.now)());
    let options = browser_gamepad_options(Arc::new(Browser), |frame| {
        (frame == 17).then(|| "player".to_owned())
    });
    assert_eq!((options.get_focused_window)().as_deref(), Some("player"));
    assert!((options.is_host_active)());
    assert!(matches!(
        (options.read_gamepads)(),
        Err(GamepadUnavailableReason::Blocked)
    ));
}
