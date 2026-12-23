# Protocol runtime

The runtime binds each request to a session, applies access policy, invokes the right handler and returns a batch of deliveries. It can run on a host thread without a DOM, a webview or a network client.

| Package | `kehto-runtime` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/runtime`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/runtime) |
| Reference | [Rust API](/api/kehto_runtime/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/runtime) |

## Create one runtime per policy boundary

Build a `RuntimeAdapter` and pass it to `create_runtime`. Choose the ACL default explicitly. Configure persistence, service providers, approval hooks, focus and time budgets to match the host. A browser host then gives this runtime to [the shell bridge](./shell.md).

| Web operation | Rust operation | Important detail |
| --- | --- | --- |
| `createRuntime(hooks)` | `create_runtime(adapter)` | The host supplies dependencies and keeps provider handles. |
| `registerService(name, handler)` | `register_service(name, handler)` | Replacing a service detaches its context. |
| `handleMessage(windowId, msg)` | `handle_message(window_id, &msg)` | For asynchronous transports prefer `handle_bound_message(&token, &msg)`. |
| `getIncEndpointId(windowId)` | `get_inc_endpoint_id(window_id)` | Public routing uses opaque endpoint IDs. |
| `destroyWindow(windowId)` | `destroy_window(window_id)` | A delayed close should call `destroy_bound_window(&token)`. |

A `SessionEntry` holds the verified identity, available domains and instance slot. A `SessionToken` distinguishes successive registrations, even if a window ID stays the same. Drive the [headless tutorial](../tutorials/runtime-implementation.md) for a complete example.

## What the runtime keeps

- **ACL and permissions.** Capability checks run before a request reaches the provider. A [scoped approval](../firewall-approvals.md) can restrict the exact operation, resource and network destination.
- **Storage.** Shared and per-instance keys live under the verified principal and build. The host chooses the persistence adapter and quota.
- **Relay and INC.** The runtime associates subscriptions and channels with live endpoints. An explicit relay subscription hint bypasses automatic selection while remaining subject to policy. Use the channel lifecycle for following events and closing a peer.
- **Local processing.** Bind [draft FLOW](../how-tos/flow.md) to a verified session. The runtime keeps the IDs, interval credits and byte budgets. Its projection retains opaque data.
- **Receipts and updates.** The replay detector, manifest cache, event buffer and pending-update hooks are available separately. Use the registration token when setting or clearing a pending update.

## Drive the event loop

Use `RuntimeAdapter::on_deliveries_pending` to wake an idle host when a background provider queues results. Post a lightweight event and return, then call `drain_deliveries` on the owning thread. Schedule deadline checks independently. A wake can arrive after cancellation, in which case there may be nothing left to send.

Immediately before sending, require `runtime.is_current(&delivery.token)` and `!delivery.is_revoked()`. Send only `delivery.message` to the applet selected by that token. Keep the token and `delivery.lease()` if you encode the payload ahead of time. A replacement can reuse the window name, and a later grant cannot revive a revoked message. The [shell bridge](../how-tos/webviews.md) combines the frame and authorization checks for you.

For custom implementations see [registration](../how-tos/register-service.md). The [runtime migration guide](../migrations/RUNTIME-MIGRATION.md) covers callback, type and persistence differences.
