# Place services on workers

Use a native worker when a service might keep the runtime waiting. For example, a relay pool can choose destinations on its own thread while the runtime processes a close request from the same frame.

Start with an in-thread [shell](../packages/shell.md) if all your handlers return quickly. To move the runtime, pass a `RuntimeWorker` to the same `create_shell_bridge` function. The iframe, prelude, and private browser port stay with [your webview adapter](./webviews.md).

## Start the runtime and a service

This example uses the theme service so you can test the setup without a relay or a signer. Add `kehto-runtime`, `kehto-services`, and `kehto-shell` to the host. All three should use the same release.

```rust
use kehto_runtime::Runtime;
use kehto_services::{Theme, create_theme_service};
use kehto_shell::{
    RuntimeWorkerOptions, ServiceWorkerOptions, ShellRuntime,
    create_shell_bridge, start_runtime_worker,
};

let theme = create_theme_service(Theme::default());
let controls = theme.clone();
let options = RuntimeWorkerOptions::default()
    .with_service("theme", ServiceWorkerOptions::new(theme));
let worker = start_runtime_worker(Runtime::default(), options).unwrap();
let mut bridge = create_shell_bridge(worker);

assert_eq!(bridge.runtime().list_services(), ["theme"]);
assert!(bridge.get_runtime_worker_stats().is_some());
assert!(bridge.get_service_worker_stats().contains_key("theme"));

controls.publish_theme(Theme::new("#fff", "#000", "#0066cc"));
assert!(bridge.drain_deliveries().is_empty()); // No frames mounted yet.
bridge.destroy();
```

The service keeps its domain name. The host can still use the cloned controller to announce theme changes. Register each service once. A duplicate registration, missing factory, or failed setup aborts startup. Services you registered directly on `Runtime` move with it.

For a real launch, pass your configured runtime to `start_runtime_worker`. Registering a service does not expose it to every document. [Grant the domain](./grant-capability.md) when admitting the verified artifact.

## Deliver replies on the host's event loop

1. Mount the prepared `srcdoc`. Keep its `FrameId` with that mount. Accept the first `napplet.hello` only after the parent checks the sending frame and port.
2. Pass each inbound envelope and the mount's ID to `bridge.handle_message`. Send each returned `FrameDelivery.message` through the port identified by its `FrameDelivery.frame_id`. One request can send messages to other frames.
3. Call `bridge.drain_deliveries()` on subsequent event-loop ticks, including ticks without input. A relay plan can finish, a push can arrive, or an approval can expire while the applet is idle.
4. Call `bridge.close_frame(frame_id)` when the document leaves. Close the parent port and remove the matching mount. A replacement in the same window gets a fresh ID.

By default, the bridge waits for the runtime's immediate replies. Dedicated services reply asynchronously. Set `RuntimeWorkerOptions::deferred_replies` to collect the runtime's replies on a later drain too. Admission, current-session checks and teardown still wait for acknowledgements. If the UI thread cannot wait, keep the bridge on a host task and pass its deliveries back to the UI.

Use `bridge.runtime().drain_activity()` to collect the IDs of windows with recent traffic. The interval starts at the first request in a batch. Keep the parent’s source and navigation checks active between batches.

A host that manages sessions directly can use `RuntimeWorker::submit` for a nonblocking send. Capture the original `SessionToken` at registration and recheck it before delivery. A window name can be reused.

## Put a relay pool on its own thread

Use the same [relay service](../packages/services.md) you would register on the runtime. The host supplies a transport that verifies incoming events and enforces its connection policy. This factory creates that transport on the service thread.

```rust
use kehto_runtime::Runtime;
use kehto_services::{RelayPoolServiceOptions, create_relay_pool_service};
use kehto_shell::{
    RuntimeWorker, RuntimeWorkerOptions, ServiceWorkerOptions,
    WorkerError, start_runtime_worker,
};

fn place_pool<Pool>(
    runtime: Runtime,
    open: impl FnOnce() -> Result<Pool, String> + Send + 'static,
) -> Result<RuntimeWorker, WorkerError>
where
    Pool: RelayPoolServiceOptions + 'static,
{
    let relay = ServiceWorkerOptions::setup(move |_context| {
        open().map(create_relay_pool_service)
    });
    let options = RuntimeWorkerOptions::default().with_service("relay", relay);
    start_runtime_worker(runtime, options)
}
```

The service selects destinations. The runtime checks the plan against the request, obtains approval and signs outbound events before execution. An explicit `relay` in `relay.subscribe` bypasses tier selection. With `create_coordinated_relay`, it also bypasses cache reads.

Closing a subscription cancels pending selection. A late result cannot start the cancelled operation. Live streams keep their own routes even when the ordinary request table fills. Revoking `relay:write` leaves reads running. Revoking `relay:read` ends subscriptions. A later grant requires a new subscription.

## Set limits and handle failure

Use `RuntimeWorkerOptions::policy` to adjust the defaults. The worker applies the same ceilings as Kehto web.

| Setting | Default | Ceiling |
| --- | ---: | ---: |
| `rpc_timeout_ms` | 60,000 | 600,000 |
| `revoke_deadline_ms` | 2,000 | 30,000 |
| `activity_interval_ms` | 16 | 1,000 |
| `service_start_timeout_ms` | 10,000 | 60,000 |
| `service_plan_timeout_ms` | 10,000 | 120,000 |
| `max_pending_service_requests` | 4,096 | 65,536 |

A zero RPC, startup or planning timeout disables that timer. A zero revocation deadline allows no waiting. The ordinary route limit has a minimum of one. At the limit, the oldest reply can use the same live window's latest route. The service reports `KEHTO_SERVICE_WORKER_ROUTES_EVICTED` once.

When a service thread fails, open subscriptions, pending publications, and requests still waiting for a plan report `relay service unavailable`. A query already collecting results reports `relay query closed` and discards partial results, matching the web runtime. Other services remain usable. A failed runtime exchange, missed revocation deadline or overflowing runtime queue closes the runtime link. The bridge revokes remaining bindings on its next availability check. Keep polling and remove the corresponding mounts before starting a replacement.

## What changes from Kehto web

- Rust moves `Send` handlers and storage adapters into native threads. Use `RuntimeWorkerOptions::setup` for worker initialization. Browser worker URLs, JavaScript setup modules and a mirrored `localStorage` are unnecessary.
- The webview adapter owns the actual `MessagePort`. The bridge forwards authenticated envelopes over typed Rust channels. This placement runs trusted host code and grants no applet worker capability.
- The service context can check current capabilities and request authorization. Before starting delayed work, capture `context.endpoint(window_id)`. Use its `reply` for that request and `push` for declared notifications. Check the approval signal again before a delayed side effect.
- For a host policy change, drain the replies you want to keep, then call `bridge.runtime().sync_host_state(...)`. The worker discards undelivered deferred replies across that change.
- A host can transfer a bounded byte channel from `media_channel` with `bridge.attach_media_port(target, name, port)`. Retain the setup context's `media_ports` receiver on the destination thread. The target is `"runtime"` or a dedicated service name.
- Call `bridge.destroy()` during orderly shutdown. Disconnecting a native thread rejects new work and skips queued calls. A callback already inside a blocking host API must observe cancellation or its own timeout before it can exit.
