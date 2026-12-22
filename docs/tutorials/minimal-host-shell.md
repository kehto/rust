# Build a minimal host shell

Field desk runs one signed checklist called Trail kit. The parent chooses a palette and controls whether the applet can save changes. Use this example to decide where your application should take over.

## 1. Run the example

```sh
cargo run --locked -p kehto-host-shell -- --port 0
```

Open the complete URL in one browser tab. Its fragment authenticates the parent to this local process. Keep the URL private. The parent removes the fragment before it opens the applet.

![Field desk with two packed items, a palette and the messages crossing the private port](../../examples/host-shell/screenshots/desktop.png)

1. Select **Verified** and compare the digest with the `x` tag in [the signed event](https://github.com/kehto/rust/blob/main/examples/host-shell/applet/manifest.json).
2. Check **Water bottle**. Wait for **Saved** and select **Reload applet**. The box stays checked.
3. Pick **Clay**. The message log shows `theme.changed`. The palette changes in the running document.
4. Switch **Allow storage** off. The shell opens a fresh document. It has no `window.napplet.storage` and shows **This window only**. Switch it back on to recover the saved list.
5. Select **Stop host** and confirm. The process drops its in-memory state.

## 2. Choose the policy in Rust

[Desk](https://github.com/kehto/rust/blob/main/examples/host-shell/src/desk.rs) owns the applet, palette and window. The function below narrows that example to one document with one grant. Its arguments are the signed event and original HTML. The verifier checks the event ID, signature and artifact hash before creating a `VerifiedArtifact`.

```rust
use kehto_nip::{NostrEvent, verify_artifact};
use kehto_runtime::{DefaultPolicy, Identity, RuntimeAdapter, create_runtime};
use kehto_services::{Theme, create_theme_service};
use kehto_shell::{PreparedNapplet, ShellBridge, create_shell_bridge};

fn open(
    event: &NostrEvent,
    html: &[u8],
) -> Result<(ShellBridge, PreparedNapplet), Box<dyn std::error::Error>> {
    let artifact = verify_artifact(event, html)?;
    let id = Identity::new(artifact.d_tag(), artifact.artifact_hash());
    let mut runtime = create_runtime(RuntimeAdapter {
        acl_default_policy: DefaultPolicy::Restrictive,
        ..Default::default()
    });
    runtime.register_service("theme", create_theme_service(Theme::default()));
    runtime.grant(&id, "theme:read");
    let mut bridge = create_shell_bridge(runtime);
    let doc = bridge.prepare_napplet("checklist", &artifact, ["theme"])?;
    Ok((bridge, doc))
}
```

Registration supplies a handler. The grant allows this build to read the theme. The last argument to `prepare_napplet` limits which domains this document sees. Trail kit declares `shell`, `storage` and `theme` as optional, so this smaller host can open it with only `theme`.

## 3. Bind the frame

Keep `doc.frame_id` in Rust. Pass `doc.srcdoc` as data to the trusted parent. Serve `kehto_shell::WEB_PROJECTION_JS` as an ES module in that parent and call [`mountNapplet`](../how-tos/webviews.md). The module installs the parent frame policy, creates the sandbox and verifies the first private channel handoff.

Connect the trusted callbacks to the same bridge. The host chooses how to cross the native boundary.

| Parent event | Rust action |
| --- | --- |
| First valid hello | Return `bridge.accept_hello(frame_id)`. A refusal closes the mount. |
| Envelope on the bound port | Call `bridge.handle_message(frame_id, &message)` and route each delivery by **its own** frame ID. |
| Service has an update | Call `bridge.drain_deliveries()` and use the same routing table. |
| Removal, navigation, shutdown or failed handoff | Call `bridge.close_frame(frame_id)` and discard the mapping. |

Call `bridge.can_deliver(&delivery)` before forwarding a result. A delayed message can lose its authorization even while the frame is still open. Keep the registration and lease in the host. Send only `delivery.message` through the private port.

Field desk uses a loopback adapter. [Its parent module](https://github.com/kehto/rust/blob/main/examples/host-shell/web/desk.js) shows how the adapter drops responses from a previous mount. An embedded webview can replace the adapter with a native channel.

## 4. Check the boundary

```sh
cargo test --locked -p kehto-host-shell
cargo test --locked -p kehto-shell
```

These commands exercise the binary and the Rust bridge. Run the [browser suite](../guides/index.md) to check navigation, sandbox behavior and the channel itself. Next, [drive the runtime without a UI](./runtime-implementation.md) or [connect your webview](../how-tos/webviews.md).
