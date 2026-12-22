# Window management

Use `kehto-wm` for window IDs, focus, active workspace and layout hooks. A host can keep its own renderer and strategy. The crate has no dependency on a webview or a runtime.

| Package | `kehto-wm` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/wm`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/wm) |
| Reference | [Rust API](/api/kehto_wm/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/wm) |

## Manage a window

```rust
use kehto_wm::{WindowOptions, WmOptions, create_wm_service};

let mut wm = create_wm_service(WmOptions::new(()));
let id = wm.window().create(WindowOptions::new("Trail kit", "checklist")).unwrap();
wm.window().focus(&id);
wm.window().close(&id);
```

`WmOptions::new(())` selects the no-op hooks and layout. Implement `WmHostHooks` to receive changes and `LayoutStrategy` to arrange windows. Supply the available rectangle when the viewport changes. The default strategy preserves each window's geometry.

## Mapping the object API

| Web | Rust |
| --- | --- |
| `wm.window.create(options)` | `wm.window().create(options)` |
| `wm.window.move(id, label)` | `wm.window().move_to(&id, label)` |
| `wm.workspace.switch(label)` | `wm.workspace().switch(label)` |
| `wm.state.get()` | `wm.state().get()` |

The accessors borrow the service. Keep each borrow short and pass snapshots to a rendering layer. A move notifies the host, which owns membership in each workspace. A close request can arrive for an unknown ID. Keep the corresponding cleanup idempotent.

## Coordinate with the shell

The window manager does not hold a browser port. On close, retire the exact frame through `ShellBridge::close_frame` before reusing a slot. Use a separate stable instance key when you recreate views. [Field desk](../tutorials/minimal-host-shell.md) demonstrates a one-window host.
