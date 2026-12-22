# kehto-wm

Keep window identifiers, focus and a workspace label in a Rust shell. The host chooses how to lay out windows, render them and bind applets. This crate has no runtime dependencies. Window management stays local to the host and has no NAP messages.

## Open a window

```rust
use kehto_wm::{create_wm_service, WindowOptions, WmOptions};

let mut wm = create_wm_service(WmOptions::new(()));
let id = wm.window().create(WindowOptions::new("Notes", "editor")).unwrap();
wm.window().focus(&id);
wm.workspace().switch("Work");
assert_eq!(wm.state().get().focused_window_id, Some(id.clone()));
assert_eq!(wm.workspace().list()[0].window_count, 1);
wm.window().close(&id);
```

Pass a `WmHostHooks` implementation in place of `()` to receive lifecycle notifications. Pass your layout to `WmOptions::new(hooks).with_strategy(layout)`. When the viewport changes, call `wm.strategy().arrange(&windows, container)` with your own `WindowState` snapshots and a `Rect` in CSS pixels. The default `NoOpStrategy` preserves every rectangle, including minimized windows.

## Moving from the web package

| `@kehto/wm` | `kehto-wm` |
| --- | --- |
| `createWmService({ hooks, strategy })` | `create_wm_service(WmOptions { hooks, strategy })` |
| `wm.window.create({ title, class })` | `wm.window().create(WindowOptions::new(title, class))` |
| `wm.window.move(id, label)` | `wm.window().move_to(&id, label)` |
| `wm.workspace.switch(label)` | `wm.workspace().switch(label)` |
| `wm.state.get()` | `wm.state().get()` |

A move sends a notification with unchanged geometry. Workspace membership stays in the shell. The list reports one active label and the total open count. A close request always notifies the host, even for an unknown identifier. Calling `destroy()` clears the registry and retains the focus, workspace and next identifier. Close an applet's transport separately through the shell bridge.

## Verify the contract

Run `cargo test -p kehto-wm` from the workspace. The test replays a lifecycle trace captured from [the web package](https://github.com/kehto/web/blob/cce65053597a0145130761c2a3689e3a4649d55d/packages/wm/src/index.ts). To compare the fixture with that checkout, use Node 22.6 or later.

```sh
node --experimental-strip-types crates/wm/tests/web.mjs /path/to/kehto-web | diff -u crates/wm/tests/web.json -
```
