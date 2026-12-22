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
assert!(bridge.sync_host_state()); // Check bindings without consuming deliveries.
assert!(bridge.drain_deliveries().is_empty()); // No frames mounted yet.
bridge.destroy();
```

The service keeps its domain name. The host can still use the cloned controller to announce theme changes. Register each service once. Startup fails if a service appears in both the runtime registry and the worker list, if a worker lacks a factory, or if setup fails. Services you registered directly on `Runtime` move with it.

For a real launch, pass your configured runtime to `start_runtime_worker`. Registering a service does not expose it to every document. [Grant the domain](./grant-capability.md) when admitting the verified artifact.

## Deliver replies on the host's event loop

1. Mount the prepared `srcdoc`. Keep its `FrameId` with that mount. Accept the first `napplet.hello` only after the parent checks the sending frame and port.
2. Pass each inbound envelope and the mount's ID to `bridge.handle_message`. Check `bridge.can_deliver(&delivery)` before sending `delivery.message` through the port for `delivery.frame_id`. One request can send messages to other frames.
3. Call `bridge.drain_deliveries()` on subsequent event-loop ticks, including ticks without input. A relay plan can finish, a push can arrive, or an approval can expire while the applet is idle.
4. Call `bridge.close_frame(frame_id)` when the document leaves. Close the parent port and remove the matching mount. A replacement in the same window gets a fresh ID.

If a permission check is busy, keep the reply in order while `bridge.is_live(delivery.frame_id)` is true and `delivery.is_revoked()` is false. Recheck `can_deliver` before sending it on a later tick.

By default, the bridge waits for the runtime's immediate replies. Dedicated services reply asynchronously. Set `RuntimeWorkerOptions::deferred_replies` to collect the runtime's replies on a later drain too. Admission, current-session checks and teardown still wait for acknowledgements. If the UI thread cannot wait, keep the bridge on a host task and pass its deliveries back to the UI.

Use `bridge.runtime().drain_activity()` to collect the IDs of windows with recent traffic. The interval starts at the first request in a batch. Keep the parent’s source and navigation checks active between batches.

## Wake an idle host

Set `RuntimeAdapter::on_deliveries_pending` before starting the runtime. The callback runs on the thread that has work ready. It should schedule a later drain and return immediately. Calling the bridge from inside the callback can deadlock the worker.

Here a one-slot channel stands in for a UI event queue. This example uses `serde_json` and a test session to exercise `RuntimeWorker::submit` directly. In a webview, let the bridge register the verified document and call `bridge.drain_deliveries()` on the UI event.

```rust
use kehto_runtime::{Runtime, RuntimeAdapter, SessionEntry};
use kehto_shell::{ShellRuntime, start_runtime_worker};
use serde_json::json;
use std::sync::{Arc, mpsc::sync_channel};
use std::time::Duration;

let (wake, ready) = sync_channel(1);
let runtime = Runtime::new(RuntimeAdapter {
    on_deliveries_pending: Some(Arc::new(move || {
        let _ = wake.try_send(()); // A queued wake already covers this result.
    })),
    ..Default::default()
});
let mut worker = start_runtime_worker(runtime, Default::default()).unwrap();
let entry = SessionEntry::new("tab", "chat", "a".repeat(64)).with_domains(["theme"]);
let token = worker.register_session(entry).unwrap();
worker.submit(&token, &json!({"type": "theme.get", "id": "initial"})).unwrap();

ready.recv_timeout(Duration::from_secs(5)).unwrap();
let replies = worker.drain_deliveries();
assert_eq!(replies[0].token, token);
assert!(worker.is_current(&token));
assert!(!replies[0].is_revoked());
assert_eq!(replies[0].message["id"], "initial");
worker.destroy();
```

A wake carries no payload. A runtime worker combines notifications until it processes the next drain. If a permission check is busy, the worker holds the request in order and retries it. Queuing another blocked request does not repeat a wake for earlier replies.

A drain may only advance a pending relay plan. Keep a timer for host permission retries, timeouts and expiry checks. Worker threads do not schedule those deadlines for the UI.

The runtime and its dedicated workers inherit this callback. `RuntimeWorkerOptions::on_deliveries_pending` and `ServiceWorkerOptions::on_deliveries_pending` override worker queue notifications. External service events still use the runtime adapter's callback.

If you manage sessions directly, keep the original `SessionToken`. A replacement can reuse the window name, and a grant can change while the same document remains open. Before delivery, check that `worker.is_current(&token)` is true and `delivery.is_revoked()` is false. If you encode a message for later delivery, keep `delivery.lease()` with the encoded data on the host.

A busy permission check can leave a session live while temporarily preventing delivery. Use `is_live` only to decide whether to retain a binding.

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

For a custom relay service, implement both selection and execution on `RelayPlanningServiceHandler`. Return it from `ServiceHandler::relay_planner` when the worker starts. The worker checks the planner again before returning a plan and before executing it. If no planner exists, a publish fails before signing. An approved operation never falls back to the generic message handler.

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

## Receive host failure reports

Install the observers before starting the runtime. They can run on a runtime or service thread. Send an update to the host's event loop and return promptly. Calling the bridge from an observer can block both threads.

This example keeps one storage alert pending and queues one report for each failed service. The UI can use the service name to mark that feature unavailable.

```rust
use kehto_shell::{RuntimeWorkerOptions, ServiceWorkerFailure};
use std::sync::{Arc, mpsc};

let (alert, storage_alerts) = mpsc::sync_channel(1);
let (report, service_failures) = mpsc::channel::<ServiceWorkerFailure>();
let options = RuntimeWorkerOptions {
    on_persist_error: Some(Arc::new(move |_| {
        let _ = alert.try_send(());
    })),
    on_service_worker_failed: Some(Arc::new(move |failure| {
        let _ = report.send(failure);
    })),
    ..Default::default()
};
```

Keep `storage_alerts` and `service_failures` with the host. Pass `options` to `start_runtime_worker`. The callbacks carry private host diagnostics. A scoped key can identify a document, and a provider error can reveal private paths. Keep these details off the applet port.

- `on_persist_error` receives a `RuntimeWorkerPersistFailure` for every backend write error, including ACL and manifest saves during orderly shutdown. It includes the key, operation (`Set` or `Remove`) and error text. Reads and quota denials do not trigger it. Without a callback, stderr reports `KEHTO_RUNTIME_WORKER_PERSIST_FAILED` once per runtime worker.
- `on_service_worker_failed` receives a `ServiceWorkerFailure` with the registered name and diagnostic detail. It fires once when a dedicated service fails during setup or loses its link. Without a callback, stderr reports `KEHTO_SERVICE_WORKER_FAILED` once per failed service. Only live services appear in `get_service_worker_stats()`.

Always handle the result of `start_runtime_worker`. If the runtime startup deadline expires first, it returns `WorkerError::Timeout` and disconnects the observers. A blocked factory can still return later. Its result is discarded.

A normal unregister or shutdown does not count as a failed service. `terminate()` disconnects the observers immediately. A callback already running can finish.

## What changes from Kehto web

- Rust moves `Send` handlers and storage adapters into native threads. Use `RuntimeWorkerOptions::setup` for worker initialization. Browser worker URLs, JavaScript setup modules and a mirrored `localStorage` are unnecessary.
- The webview adapter owns the actual `MessagePort`. The bridge forwards authenticated envelopes over typed Rust channels. This placement runs trusted host code and grants no applet worker capability.
- The service context can check current capabilities and request authorization. Before starting delayed work, capture `context.endpoint(window_id)`. Use its `reply` for that request and `push` for declared notifications. Check the approval signal again before a delayed side effect.
- After changing a shared adapter, call `bridge.sync_host_state()` to recheck prepared and mounted documents without consuming their deliveries. The next `bridge.drain_deliveries()` also runs this check.
- To run a policy change in order with the worker's requests, first drain the replies you want to keep. Then call `bridge.runtime().sync_host_state(update)` with a closure that receives `&mut Runtime`. The worker discards deferred inputs and replies from the previous host state.
- A host can transfer a bounded byte channel from `media_channel` with `bridge.attach_media_port(target, name, port)`. Retain the setup context's `media_ports` receiver on the destination thread. The target is `"runtime"` or a dedicated service name.
- Call `bridge.destroy()` during orderly shutdown. Disconnecting a native thread rejects new work and skips queued calls. A callback already inside a blocking host API must observe cancellation or its own timeout before it can exit.
