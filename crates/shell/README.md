# kehto-shell

Run a verified napplet in a sandboxed iframe. Kehto builds the document,
installs the browser prelude and binds the private message port to one Rust
runtime session. Your host chooses the webview, transport and user interface.

## Quick start

To try the complete [Field desk example](https://github.com/kehto/rust/tree/main/examples/host-shell),
run this command from the Kehto workspace. Open the full URL it prints, check a
list item and reload the applet. Then turn storage off to see a fresh document
without `window.napplet.storage`.

```sh
cargo run --locked -p kehto-host-shell
```

To embed the shell in your own Rust app, add the two crates by path.

```sh
cargo add --path /path/to/kehto-rust/crates/nip
cargo add --path /path/to/kehto-rust/crates/shell
```

This host accepts a signed NIP-5D event and the original HTML bytes. It offers
only theme and optional shell readiness. Preparation fails if the applet
requires another domain.

```rust
use kehto_nip::{NostrEvent, verify_artifact};
use kehto_shell::{
    DefaultPolicy, OriginIdentity, PreparedNapplet, Runtime, ShellAdapter,
    ShellBridge, create_shell_bridge,
};

fn open(
    event: &NostrEvent,
    html: &[u8],
) -> Result<(ShellBridge, PreparedNapplet), Box<dyn std::error::Error>> {
    let artifact = verify_artifact(event, html)?;
    let identity = OriginIdentity::from(&artifact).identity();
    let mut runtime = Runtime::new(ShellAdapter {
        acl_default_policy: DefaultPolicy::Restrictive,
        ..Default::default()
    });
    runtime.grant(&identity, "theme:read");
    let mut bridge = create_shell_bridge(runtime);
    let frame = bridge.prepare_napplet("reader", &artifact, ["theme", "shell"])?;
    Ok((bridge, frame))
}
```

Keep the bridge and `frame.frame_id` in Rust. Pass `frame.srcdoc` as a string to
the trusted parent. It contains the content security policy (CSP) and prelude
ahead of the applet's scripts. The verified artifact retains its original bytes.

## Bind the webview

Serve `WEB_PROJECTION_JS` as an ES module in the trusted parent page. A Tauri
command, Swift message handler or Iced application event can carry each
callback. Restrict native access to that trusted page. The child must have no
way to call the host directly, pick a `FrameId` or invoke another frame's
callbacks. If the webview cannot isolate native APIs from subframes, use a
separate authenticated parent transport.

Set the parent referrer policy to `no-referrer`. Keep secrets out of the parent
URL and use `render_napplet_host_base` when it contains private parameters.
Allow the inline bootstrap in the inherited CSP. The module installs
`frame-src 'none'` before insertion, so use a dedicated parent if other views
need to navigate frames. Keep the `allow-scripts` sandbox and realm locks intact.

Here `callbacks` belongs to one preparation. The host supplies all three
functions and keeps a separate mount for each document.

```js
import { mountNapplet } from "./kehto-projection.js"

export function mount(container, srcdoc, callbacks) {
  return mountNapplet(container, srcdoc, {
    onHello: () => callbacks.acceptHello(),
    onMessage: message => callbacks.receive(message),
    onClose: reason => callbacks.close(reason)
  })
}
```

| When | Host action |
| --- | --- |
| Immediately before insertion | Call `bridge.can_mount(id)` after any delay. If false, discard the document and call `close_frame(id)`. Use `check_mount` to retry a busy policy check before inserting anything. |
| `onHello` | Return `bridge.accept_hello(id)`. The parent checks the exact source window and one transferred port before this callback. A rejected or repeated handoff closes the mount. |
| `onMessage` | Pass the envelope to `bridge.handle_message(id, &message)`. For every returned `FrameDelivery`, call `send` on the mount for its **destination** `frame_id`. A reply can target a different applet. |
| Service wake, policy change or teardown | Route `bridge.drain_deliveries()` the same way. Check `bridge.can_deliver(&delivery)` before a delayed send. Drop revoked deliveries. If the frame is live but the policy check is busy, keep unrevoked messages queued in order. |
| `onClose` or mount failure | Call `bridge.close_frame(id)`, release the mount and drain peer notifications. Never reuse a prepared document. |
| Rust revokes the frame | Set `ShellBridgeOptions::on_napplet_revoked` to destroy that exact mount. Closing twice is harmless. |

Only the initial `napplet.hello` crosses the window boundary. Subsequent
messages use the private port. An applet discovers domains by checking
`window.napplet`. If the host exposes `shell`, the first `shell.ready` receives
`shell.init` with the domain and service snapshot. Other domains work without
that exchange.

## Choose a policy

- **Host grants.** `prepare_napplet` intersects the offered domains with live
  bindings and per-identity restrictions. Without a permission adapter, the
  host decides the complete list. The runtime defaults to a permissive ACL.
  Use `DefaultPolicy::Restrictive` and grant each operation explicitly, as in
  the example. Exposing `storage` still requires `state:read` or `state:write`
  for the corresponding operations.
- **Scoped approvals.** Configure `ShellAdapter::permissions` and use
  `admit_browser_document` with a `BrowserAdmissionRequest` to require approval.
  The checked manifest and artifact identify the requester. A denied required
  interface stops launch. Optional interfaces can be omitted. For a native
  UI, drive `begin_browser_admission`, `answer_browser_admission` and
  `poll_browser_admission`. Keep each ticket in trusted host state. Cancel
  abandoned tickets and poll them once to release the pending registration.
- **Browser network access.** Leave `remote_sources` empty for isolation or
  register a `resource` service for mediated access. Direct access requires
  approval for each CSP directive and origin. It excludes `resource` and
  bypasses host metering. Destroy the document when that approval ends.
- **Backend changes.** Use `CapabilityHooks::is_available` for live provider
  checks and `resolve_environment` for per-identity limits. Keep these probes
  fast and free of side effects. Losing a prepared service or grant retires
  the document. Call `sync_host_state()` to recheck all frames immediately.
  Use `is_configured` to describe setup state in the host UI.

## Compose a host

| Need | API |
| --- | --- |
| Persistent state | `adapt_hooks(adapter, FileStorage::open(private_profile_directory)?)` stores scoped state, ACL and manifest snapshots. Keep the directory private. `MemoryStorage` lasts for the process. |
| Stable applet instances | `prepare_instance(window_id, instance_id, &artifact, grants)` keeps a host-owned storage slot across window changes. `prepare_napplet` uses the window ID as the instance ID. Storage also distinguishes signed manifest identities. |
| Service routing | Register handlers on `Runtime` before preparation. Use `create_identity_proxy`, `create_theme_proxy`, `create_keys_proxy`, `create_media_proxy` or `create_notify_proxy` for domain-specific routing. |
| Host events | Use `publish_theme` and `publish_identity_changed` for protected updates. `inject_event` and `TOPICS` support host event delivery. |
| Worker placement | Pass `start_runtime_worker(runtime, options)?` to `create_shell_bridge`. Arrange a wake-up to drain asynchronous replies. |
| Temporary pauses | Return `NappletMessageDecision::Defer` from `filter_napplet_message`, then call `release_deferred`. The combined queue holds 1,024 envelopes per frame. Overflow revokes the frame. Rejecting established INC emissions, broadcasts or closes revokes the sender and notifies peers. |

## Reference

- [Webview integration](https://github.com/kehto/rust/blob/main/docs/how-tos/webviews.md)
- [Approval policy and prompts](https://github.com/kehto/rust/blob/main/docs/firewall-approvals.md)
- [NIP-5D conformance](https://github.com/kehto/rust/blob/main/docs/policies/NIP-5D-CONFORMANCE.md)
- [Web shell API](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell)

Run `cargo doc -p kehto-shell --open` for the Rust API and
`cargo test -p kehto-shell` for the shell tests.
