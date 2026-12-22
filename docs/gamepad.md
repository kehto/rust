# Controller input

When two napplets share a controller, only the one with input focus should see
a button press. Register one [gamepad service](./packages/services.md) per
runtime. Give it a native reader and the host's decision about which window
owns input. The service sends a neutral snapshot to the previous owner when
focus moves.

## Connect a native reader

Expose `gamepad` to the verified session and configure
[scoped approvals](./firewall-approvals.md). The runtime checks the interface
grant. The service then requests the host-private `gamepad:input` resource
before reading any controllers for that subscriber. One grant covers every
slot because the protocol gives the napplet no device handle.

The host owns the event loop. Keep the refresh handle when you move the service
into the runtime. In this example the platform supplies `read`, and the window
manager updates `Focus` on activation, visibility and focus changes.
`GamepadServiceOptions` treats the host as inactive until you supply
`is_host_active`.

```rust
use kehto_runtime::Runtime;
use kehto_services::{
    GamepadRefresh, GamepadSample, GamepadServiceOptions, create_gamepad_service,
};
use std::sync::{Arc, RwLock};

#[derive(Default)]
struct Focus {
    visible_and_active: bool,
    window: Option<String>,
}

fn attach_gamepad(
    runtime: &mut Runtime,
    read: impl Fn() -> GamepadSample + Send + Sync + 'static,
    focus: Arc<RwLock<Focus>>,
) -> GamepadRefresh {
    let owner = focus.clone();
    let service = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(read),
        is_host_active: Box::new(move || {
            focus.read().is_ok_and(|state| state.visible_and_active)
        }),
        get_focused_window: Box::new(move || {
            owner.read().ok()?.window.clone()
        }),
        ..Default::default()
    });
    let poll = service.refresh_handle();
    runtime.register_service("gamepad", service);
    poll
}

let mut runtime = Runtime::default();
let focus = Arc::new(RwLock::new(Focus::default()));
let poll = attach_gamepad(&mut runtime, || Ok(Vec::new()), focus);
assert!(!poll.should_poll());
```

Replace the empty reader with a platform callback returning
`Ok(Vec<Option<GamepadPadSample>>)`. Keep gaps as `None` and preserve each
controller's `index`. Supply the last input change time in milliseconds.
Return `Err(GamepadUnavailableReason::Blocked)` for a platform denial or
`Err(GamepadUnavailableReason::Unavailable)` when the host cannot read input.

1. On a display tick, call `poll.refresh()` if `poll.should_poll()` is true.
   One read supplies all subscribers.
2. On focus, visibility, connection or disconnection changes, update the host
   state, release any locks and call `poll.refresh()` immediately. This also
   lets the reader recover after an unavailable state stopped polling.
3. Drain `runtime.drain_deliveries()` after refreshing. Forward each delivery
   through the [bound transport](./how-tos/webviews.md) for its original
   session. Handle the initial snapshot returned by subscription dispatch too.
   If input changes twice before you drain, the latest snapshot wins.

Unsubscribe, session retirement, revocation and service removal stop delivery.
The service processes up to 32 subscription requests per window per second.
It always honors a well-formed unsubscribe.

## Bind a browser frame

The [shell projection](./packages/shell.md) calls
`denyNappletControllerAccess(iframe)` before mounting the napplet document.
It preserves unrelated Permissions Policy entries and denies `gamepad`,
`hid` and `usb`. If you supply your own projection, block every native
controller path before loading the document.

Implement `BrowserGamepadHost` on the trusted side. Its `focused_frame()`
returns an opaque frame handle. Pass the host and a lookup in your live
frame registry to `browser_gamepad_options(host, resolve_window)`, then pass
those options to `create_gamepad_service`. Return `None` for an unknown frame.
Never accept a window ID from the napplet as evidence of focus.

The prelude keeps `navigator.getGamepads` untouched. It exposes
`window.napplet.gamepad` when the domain is present. The optional native API
replacement in [NAP-GAMEPAD](https://github.com/napplet/naps/blob/0b28f77e3dfa0f07dd7c0f9d61a7090ee99f3a5e/naps/NAP-GAMEPAD.md)
would extend injection beyond the [NIP-5D namespace](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md).
Kehto leaves that proposal open. The [revision table](./reference/protocols.md)
records the drafts used by this port.

## Read the snapshot in a napplet

The prelude subscribes on first use and accepts state from the parent.
`getGamepads()` returns a copy of the cached slots. `onChange(handler)`
returns a subscription handle. Closing the handle removes that listener.
The frame's lifetime controls the wire subscription.

| Snapshot | What to do |
| --- | --- |
| `available` and `focused` | Read live controls. Route players by controller index. |
| `available` and unfocused | Keep connection metadata. Ignore the zeroed controls and timestamp. |
| `available: false`, `reason: "blocked"` | Offer a keyboard or pointer fallback. The host or platform denied access. |
| `available: false`, `reason: "unavailable"` | Check the reader and approval setup. Keep alternate controls usable. |

Treat lost focus as idle input. When focus returns, use the first snapshot
as a baseline so a held button cannot trigger a new action.

## Test focus and disconnects

Use [kehto-mocks](./packages/mocks.md) to drive a button press without
hardware. This checks what two windows observe when the input owner changes.

```rust
use kehto_mocks::{MockOptions, create_mock_gamepad_service};
use serde_json::json;

let pad = create_mock_gamepad_service(MockOptions::default());
for window in ["one", "two"] {
    pad.dispatch(window, &json!({"type": "gamepad.subscribe"}));
}
pad.gamepad_press("one", 0, 0, None);
let sent = pad.mock.sent();
let one = sent.iter().rev().find(|d| d.window_id == "one").unwrap();
assert_eq!(one.message["pads"][0]["buttons"][0]["pressed"], true);

pad.gamepad_set_focus(Some("two"));
let sent = pad.mock.sent();
let one = sent.iter().rev().find(|d| d.window_id == "one").unwrap();
let two = sent.iter().rev().find(|d| d.window_id == "two").unwrap();
assert_eq!(one.message["pads"][0]["timestamp"], 0);
assert_eq!(one.message["pads"][0]["buttons"][0]["pressed"], false);
assert_eq!(two.message["pads"][0]["buttons"][0]["pressed"], true);
```

With a physical controller, hold a button while switching windows. Confirm
that the former owner immediately sees neutral input. Hide the host, release
the button, then restore focus. No window should report a new press.
Disconnect the controller and check that all subscribers see an empty slot.
Repeat with access denied and confirm the native reader stays idle.
