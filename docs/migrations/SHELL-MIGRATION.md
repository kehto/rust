# Move a web shell to a Rust host

Keep a trusted parent document in the webview. Your app still decides how to
create that view, expose a private native interface to the parent and schedule
work on the UI thread. `kehto-shell` supplies both sides of the iframe boundary.

- In Rust, `ShellBridge` prepares verified HTML, fixes the domains for that
  document, and binds its runtime registration to a fresh `FrameId`.
- In the parent, `mountNapplet` from `WEB_PROJECTION_JS` creates an iframe
  with `sandbox="allow-scripts"`, checks the first port handoff and owns
  the iframe and its port. Keep `allow-same-origin` out of this sandbox.
- In the applet, the injected prelude installs `window.napplet` before any
  authored script runs. The applet continues to use the web binding.

A Tauri command, a Swift delegate or an Iced application message can connect
the first two pieces. The [webview guide](../how-tos/webviews.md) shows the
parent callbacks. Each embedding app supplies and tests its native transport.

## Match the web entry points

| Web | Rust or parent module | Migration detail |
| --- | --- | --- |
| `createShellBridge(hooks, options)` | `create_shell_bridge(runtime)` or `ShellBridge::with_options(runtime, options)` | Build the runtime first. Put bridge callbacks and capability hooks in `ShellBridgeOptions`. |
| `buildShellCapabilities(hooks, services)` | `build_shell_capabilities(&hooks, &services)` | Reports available bindings. A document still needs explicit grants. |
| `resolveShellEnvironment(...)` | `resolve_shell_environment(&hooks, &services, &origin, &grants)` | The bridge computes a restricted environment for each launch. |
| `prepareNappletSrcdoc(html, options)` | `bridge.prepare_napplet(window_id, &artifact, grants)` | The result includes `srcdoc`, the fresh frame ID and the document’s environment. |
| `admitBrowserDocument(...)` | `admit_browser_document(&mut bridge, request)` | Requires scoped approval. The host can also run the nonblocking flow below. |
| `originRegistry.register(...)`, `bridge.observeFrame(...)` | `mountNapplet(container, srcdoc, callbacks)` in the trusted parent | Keep one callback set per prepared frame. The bridge manages the Rust registry. |
| `bridge.handleMessage(event)` | `bridge.handle_message(frame_id, &message) -> Vec<FrameDelivery>` | The parent validates browser events. Rust accepts envelopes from the bound channel. |
| `bridge.releaseDeferred(windowId)` | `bridge.release_deferred(frame_id) -> DeferredRelease` | Read `released` and deliver every item in `deliveries`. |
| `publishTheme(theme)`, `publishIdentityChanged(pubkey)` | `bridge.publish_theme(&theme)`, `bridge.publish_identity_changed(pubkey)` | Route the returned deliveries to their individual destinations. |
| `revokeNapplet(windowId, reason)` | `bridge.revoke_napplet(frame_id, reason)` or `bridge.close_frame(frame_id)` | A close callback owns one mount even if a later document reuses its window name. |

If you already own admission and lifecycle handling,
`prepare_napplet_srcdoc(&artifact, &domains)` returns just the rendered HTML.
It creates no registration. `prepare_napplet` already includes the content
security policy and namespace prelude. Injecting a second bootstrap risks a
second port handoff, which retires the document.

## Verify the handoff in Rust

This test reads the signed `theme` fixture from the manual’s test crate.
Run it with `cargo test -p kehto-doc-tests --doc` in the workspace. In your
host, supply the signed event and original HTML from
[artifact verification](./NIP-5D-EVENT-SCHEMA.md). The test invokes
`accept_hello` to simulate the parent’s successful checks. A live host waits
for the actual `onHello` callback.

```rust
use kehto_nip::{NostrEvent, verify_artifact};
use kehto_runtime::{DefaultPolicy, Identity, RuntimeAdapter, create_runtime};
use kehto_services::{Theme, create_theme_service};
use kehto_shell::create_shell_bridge;
use serde_json::json;
use std::{fs, path::Path};

let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/shell/tests/fixtures");
let signed = fs::read(fixtures.join("theme.json")).unwrap();
let event: NostrEvent = serde_json::from_slice(&signed).unwrap();
let bytes = fs::read(fixtures.join("artifact.html")).unwrap();
let artifact = verify_artifact(&event, &bytes).unwrap();

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..RuntimeAdapter::default()
});
runtime.register_service("theme", create_theme_service(Theme::default()));
let app = Identity::new(artifact.d_tag(), artifact.artifact_hash());
assert!(runtime.grant(&app, "theme:read"));

let mut bridge = create_shell_bridge(runtime);
let prepared = bridge.prepare_instance("view", "workspace", &artifact, ["theme"]).unwrap();
let frame = prepared.frame_id;
assert!(!prepared.environment.capabilities.supports("shell"));
assert!(bridge.can_mount(frame));
assert!(!bridge.is_bound(frame));
assert!(bridge.accept_hello(frame));

let replies = bridge.handle_message(frame, &json!({"type": "theme.get", "id": "palette"}));
assert_eq!(replies[0].frame_id, frame);
assert_eq!(replies[0].message["type"], "theme.get.result");
assert_eq!(replies[0].message["id"], "palette");
assert!(bridge.close_frame(frame));
assert!(!bridge.is_bound(frame));
```

The manifest requires `theme` and lists `shell` and `storage` as optional.
The host supplies just `theme`. A missing required domain returns
`ShellError::MissingRequirements`. An optional domain can be absent.
`prepare_instance` lets the host keep a stable storage slot when a window name
changes. Each preparation still gets a new document handle.

## Wire the parent once per mount

1. Restrict native commands to the trusted parent. Install `frame-src 'none'`
   on that document before creating an applet frame. Apply a no-referrer
   policy and keep credentials out of the parent URL.
2. Serve `kehto_shell::WEB_PROJECTION_JS` as an ES module in the parent.
   Keep the frame ID on the trusted side. After any wait between preparation
   and insertion, recheck `bridge.can_mount(frame_id)`. Pass the prepared
   `srcdoc` as data to `mountNapplet`. Keep the original verified bytes
   separate for hashing and caching.
3. Return the boolean from `bridge.accept_hello(frame_id)` through
   `onHello`. The module accepts a single `napplet.hello` from the exact
   frame with one unclaimed port. The bootstrap creates the channel and
   transfers that port to the parent. Send subsequent traffic over the port.
4. In `onMessage`, forward each envelope with the frame ID captured at
   mount time. Route results from `handle_message` and
   `bridge.drain_deliveries()` by each result’s own `frame_id`. Recheck
   `bridge.can_deliver(&delivery)` after an asynchronous wait, then call
   that mount’s `send(message)`. See [worker placement](../how-tos/worker-placement.md)
   for transient contention. Never retry a failed delivery against a replacement.
5. Connect `onClose` to `bridge.close_frame(frame_id)`. Wire
   `ShellBridgeOptions::on_napplet_revoked` in the other direction to
   `mount.destroy()`. Make cleanup safe to repeat and release any prepared
   frame if mounting fails. The parent explicitly closes the port and
   removes the iframe.

An iframe’s window reference survives navigation. A second load, another
window message from that frame, an invalid handoff, a nested browsing context
or a port failure ends the binding. Start a fresh mount from verified bytes.
Rust keeps the nested-context and resource-hint protections enabled. The web
experimental switches that turn those protections off have no Rust equivalent.

## Move prompts and background work

For native prompts, start with
`bridge.begin_browser_admission(BrowserAdmissionRequest::new(window_id, &artifact, grants))`.
On `BrowserAdmissionProgress::Prompt`, retain the ticket in the host, present
the prompt in trusted UI and call `answer_browser_admission(ticket, answer)`.
For `Waiting`, call `poll_browser_admission(ticket)` when the pending decision
settles. Mount only the document returned by `Prepared`. To cancel, call
`ticket.cancel()` and poll it to release the pending registration.

For a separate runtime thread, pass the result of
`start_runtime_worker(runtime, options)` to `create_shell_bridge` after
handling startup errors. Keep DOM and native UI operations on their owning
thread. See [worker placement](../how-tos/worker-placement.md).

## Check discovery and teardown

Probe `window.napplet.theme` locally. If the host also exposes `shell`, its
binding installs the receiver before sending `shell.ready` and keeps the first
`shell.init` for that document. This optional exchange describes the
environment. The private channel already established the document’s identity.
Remove any old `window.nostr` injection. Keep signing permissions and keys
with the host.

Run `cargo test -p kehto-shell --test bridge --test projection`. In each
supported webview, repeat the theme request with `shell` absent, attempt a
second handoff and reload while a reply is pending. Check that the old port
closes and the replacement receives no stale message.

[Shell package](../packages/shell.md) · [Migration guides](./index.md)
