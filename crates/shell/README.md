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

### Local processing with FLOW

Register a `FlowService` and grant `flow` only to an authorized verified
document. `WEB_FLOW_JS` exports `createFlowService` in the trusted parent.
Supply `flow.bind(windowId, gate)` to `mountNapplet` under its `flow` option.
The gate invokes `ShellBridge::flow_command` on the bound frame. The parent
keeps binary values on that private port. Existing JSON callbacks and
`frame.send` cannot submit FLOW envelopes.

See the [local Wasm host](https://github.com/kehto/rust/tree/main/examples/flow-web)
for a working gate and lifecycle. The [draft contract](https://github.com/napplet/naps/pull/170)
requires [the Web value and transfer proposal](https://github.com/napplet/naps/pull/166).
The current NIP-5D wire wording still specifies JSON objects.

### Channels and intents

The applet opens a channel with the runtime-attested endpoint from an INC
event's `sender`, a channel's `peer` or the host's
`Runtime::get_inc_endpoint_id`. A manifest name can identify several running
instances. Only an endpoint identifies the intended one. A closed endpoint
leaves a terminal notice for its peers.

Use `normalize_intent_uri` to apply the same query rules as the browser.
For example, `napplet:profile/open?q=a+b%20c` names the convention
`TOPICS.profile_open` and supplies the text `a+b c`. A query and an explicit
payload would compete for the same field, so the parser rejects that pair.
Register `intent.onDelivery` in the receiving applet. With both domains
enabled, the default compatibility setting allows an older exact-topic INC
listener to consume an otherwise unhandled delivery. This warns once per
frame. Set `NappletCompatOptions::intent_over_inc` to false for strict
buffering. See the [compatibility register](https://github.com/kehto/rust/blob/main/docs/compatibility.md)
for the remaining migration paths.

After the resolver accepts an invocation, retain the work until the verified
target can receive it. Pass only the trusted handler and public delivery to
`bridge.deliver_intent(target_id, &work.handler, &work.delivery)`. The bridge
checks the selected catalog ID, exact signed convention, live port and
`intent:read` grant. A `None` result leaves the work with the host. See the
[intent handoff guide](https://github.com/kehto/rust/blob/main/docs/how-tos/intent-handoff.md)
for the source and target lifetimes.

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

## Show approvals in the parent

For browser controls, serve `WEB_APPROVAL_JS` and the optional
`BROWSER_APPROVAL_UI_STYLES` alongside the trusted parent. Call
`connectBrowserApprovalUi({ mount, labelForPrincipal, exchange })` there.
The host provides labels and a private `exchange` callback. Keep one
`create_browser_approval_ui(Default::default())` per permission manager.
Route management commands through the live runtime so revocations reach
active sessions.

```rust
use kehto_shell::{
    BrowserApprovalCommand, BrowserApprovalState, BrowserApprovalUi, ShellBridge,
};

fn exchange(
    bridge: &mut ShellBridge,
    ui: &mut BrowserApprovalUi,
    command: BrowserApprovalCommand,
) -> Option<BrowserApprovalState> {
    let state = bridge.runtime_mut().with_permissions(|live| ui.manage(live, command));
    bridge.sync_host_state();
    state
}
```

For a launch prompt, send `BrowserApprovalPrompt::from(prompt.as_ref())` to the parent
and retain the original prompt and ticket in Rust. Validate the returned
`BrowserApprovalReply` with `answer_for` before `answer_browser_admission`.
Launch prompts omit standing rules. For operation prompts that offer standing
rules, use `BrowserApprovalUi::answer_approval` to apply the choice to the
original ticket. Use `prompt.signal.listen()` to get an `ApprovalListener`.
Dismiss the dialog when it reports cancellation. Destroy the UI when its
parent closes.

## Compose a host

| Need | API |
| --- | --- |
| Persistent state | `adapt_hooks(adapter, FileStorage::open(private_profile_directory)?)` stores scoped state, ACL and manifest snapshots. Keep the directory private. `MemoryStorage` lasts for the process. |
| Stable applet instances | `prepare_instance(window_id, instance_id, &artifact, grants)` keeps a host-owned storage slot across window changes. `prepare_napplet` uses the window ID as the instance ID. Storage also distinguishes signed manifest identities. |
| Service routing | Register handlers on `Runtime` before preparation. Use `create_identity_proxy`, `create_theme_proxy`, `create_keys_proxy`, `create_media_proxy` or `create_notify_proxy` for domain-specific routing. |
| Relay services | Implement `RelayPlanningServiceHandler` and expose it through `ServiceHandler::relay_planner`. Use `is_relay_planning_service_handler` to check that a provider supports both planning and execution. |
| Host events | Use `publish_theme` and `publish_identity_changed` for protected updates. `inject_event` and `TOPICS` support host event delivery. |
| Host records | `ManifestCache` tracks verified versions. `AudioManager` tracks each player and its mute state. The host applies those choices to its audio backend. |
| Worker placement | Pass `start_runtime_worker(runtime, options)?` to `create_shell_bridge`. Arrange a wake-up to drain asynchronous replies. |
| Temporary pauses | Return `NappletMessageDecision::Defer` from `filter_napplet_message`, then call `release_deferred`. The combined queue holds 1,024 envelopes per frame. Overflow revokes the frame. Rejecting established INC emissions, broadcasts or closes revokes the sender and notifies peers. |

For [controller input](https://github.com/kehto/rust/blob/main/docs/gamepad.md),
register the gamepad service and route focus through the host. The projection
blocks direct controller access. [Model providers](https://github.com/kehto/rust/blob/main/docs/llm.md)
are host utilities. The pinned protocol set has no LLM namespace.

### Offer an update

Check that the verified candidate and the bound document have the same
catalog ID. Keep the frame ID and its original `SessionToken` while the host
asks about the new hash. Attach a callback with
`PendingUpdate::new(entry, candidate.artifact_hash()).with_resolver(callback)`,
then call `runtime.set_pending_update(&token, update)`. Use
`ShellAdapter::on_pending_update` to refresh the host UI. Read the active
proposal with `runtime.session_registry().get_pending_update(window_id).cloned()`.

The dialog can call `update.resolve(PendingUpdateAction::Accept)` or choose
`Block` once. Clearing or replacing the proposal or closing the frame expires
its callback. Recheck the frame and token before acting on the answer and
clear the proposal with `runtime.clear_pending_update(&token)`. Accepting keeps the
current document running until the host closes it and prepares the new
artifact with fresh grants and a new private port.

### Observe message delivery

`on_napplet_message` sees incoming envelopes before filtering.
`on_send_to_napplet` receives the trusted destination window ID and the
outbound envelope once the bridge releases it to the host. This includes
`shell.init`, replies and pushes in both runtime placements. To count messages,
keep the type and leave private payloads out of diagnostics.

```rust
use kehto_shell::{ShellBridge, ShellBridgeOptions, ShellRuntime};
use std::sync::mpsc::{Receiver, sync_channel};

fn observed<R: ShellRuntime>(runtime: R) -> (ShellBridge<R>, Receiver<(String, String)>) {
    let (events, observations) = sync_channel(64);
    let options = ShellBridgeOptions {
        on_send_to_napplet: Some(Box::new(move |window, message| {
            if let Some(kind) = message["type"].as_str() {
                let _ = events.try_send((window.to_owned(), kind.to_owned()));
            }
        })),
        ..Default::default()
    };
    (ShellBridge::with_options(runtime, options), observations)
}
```

This bounded channel drops diagnostics when full. The host still gets the
delivery. The callback runs before the transport sends the message, so it
cannot confirm receipt. Recheck `bridge.can_deliver(&delivery)` after any
delay. Rechecking leaves the observer count unchanged.

## Moving a Web host to Rust

| Web entry point | Rust or trusted parent |
| --- | --- |
| `createShellBridge(hooks, options)` | Build `Runtime::new(hooks)` and pass it to `ShellBridge::with_options`. The bridge also accepts a placed runtime worker. |
| `observeFrame`, `bindPort`, `getPort` | `mountNapplet` owns the exact source, load and nested-frame checks, and private port for its entire lifetime. Keep the returned mount. Its `send` and `destroy` methods are the parent-side transport. |
| `onUnroutedMessage` | Pass the observer to `mountNapplet`. It receives the origin, optional message type and either `no-source-window` or `unregistered-window`. A shared function runs once per unmatched parent event. |
| `originRegistry.register`, `setEnvironment`, `getRegistrationId` | A verified preparation records a frozen environment and returns a fresh `FrameId`. `accept_hello` consumes the single handoff. The host cannot overwrite a live identity or grant set through the registry. |
| `originRegistry` lookups | Use `bridge.origin_registry()` with `get_frame_id`, `get_window_id`, `get_all_window_ids`, `get_identity`, `get_environment` and `is_spent`. Call `close_frame` to unregister one source or `clear_frames` to replace the parent while keeping the runtime. |
| `postToNapplet`, `getNappletTarget` | Use the registered destination of each `FrameDelivery` and the trusted mount's `send`. Check `can_deliver` to catch grants withdrawn while a reply waited. |
| Proxy methods | All five proxy types share `DomainProxy::dispatch`. Keys, media and notifications also expose `emit`. Direct theme and identity emits fail to compile. Use the bridge's checked publish methods. |
| `ShellAdapter` callbacks | Keep `on_acl_check`, `get_focus_context` and `on_firewall_event` on the runtime adapter. Set `on_napplet_message`, `filter_napplet_message`, `on_napplet_revoked` and `capabilities` in `ShellBridgeOptions`. Handle a hash mismatch at `verify_artifact`, before preparing a frame. |
| Standalone ACL checks | Pass `EnforceConfig` to `create_enforce_gate_with` or `NapEnforceConfig` to `create_nap_enforce_gate_with`. Authenticate the source first. Reject unresolved identities in the checker. |
| `RuntimeWorkerSetup.onSendToNapplet` | Set `ShellBridgeOptions::on_send_to_napplet` to observe checked deliveries for a native or worker runtime. |
| `registerConsentHandler` | For older firewall policies, call `bridge.register_consent_handler` before launch. Keep `event.consent_request()` and return `None` for a deferred dialog. Call `request.resolve(allowed)` once and drain the bridge. The original request stays denied. New hosts use scoped approvals. |
| Service and worker hooks | Supply native handlers from `kehto-services` or implement `ServiceHandler`. Set `ShellAdapter::on_deliveries_pending` to wake the host loop. Worker setup uses native channels and supports ordered updates through `RuntimeWorker::sync_host_state`. |

## Reference

- [Webview integration](https://github.com/kehto/rust/blob/main/docs/how-tos/webviews.md)
- [Approval policy and prompts](https://github.com/kehto/rust/blob/main/docs/firewall-approvals.md)
- [Browser approval controls](https://github.com/kehto/rust/blob/main/docs/how-tos/browser-approvals.md)
- [NIP-5D conformance](https://github.com/kehto/rust/blob/main/docs/policies/NIP-5D-CONFORMANCE.md)
- [Web shell API](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell)

Run `cargo doc -p kehto-shell --open` for the Rust API and
`cargo test -p kehto-shell` for the shell tests.
