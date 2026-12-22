# Port web service handlers to Rust

Start with one domain that your host already serves. Keep its request and reply
objects as fixtures. Register the Rust handler under the same wire domain, then
replay those fixtures through the runtime. A direct handler test checks the
payload. A runtime test also checks the sender, permissions and recipient.

`kehto-runtime` defines `ServiceHandler`. Depend on `kehto-services` when you
want a reference implementation or a provider interface. A host with its own
handlers can implement the runtime trait directly.

## Translate a handler

| Web `ServiceHandler` member | Rust trait member | Migration detail |
| --- | --- | --- |
| `descriptor` | `descriptor(&self) -> ServiceDescriptor` | Return owned metadata. `ServiceDescriptor::new(name, version)` leaves the description empty. |
| `handleMessage(windowId, message, send)` | `handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value))` | Borrow the input and pass owned replies to `send` during the call. |
| `onRegistered(context)` | `on_registered(&mut self, context: ServiceRuntimeContext)` | Keep the context if a reply or push can arrive later. |
| `messageCapabilities`, `pushCapabilities` | `message_capabilities(&self)`, `push_capabilities(&self)` | For extensions, return exact type names mapped to `Option<String>`. An explicit `None` requires the domain grant alone. An absent key leaves the type unavailable. |
| `onPermissionDenied(windowId, message, reason, send)` | `on_permission_denied(&mut self, window_id, message, reason, send)` | An extension owns its denial response. Built-in domains keep their protocol errors. |
| `onCapabilityRevoked(windowId, capability)` | `on_capability_revoked(&mut self, window_id, capability: Option<&str>)` | Cancel affected work. `None` covers the whole blocked principal. |
| `onPermissionRevoked(windowId)` | `on_permission_revoked(&mut self, window_id)` | The default calls `on_window_destroyed`. Override it if the service must retain replay history. |
| `onWindowDestroyed(windowId)`, `onUnregistered()` | `on_window_destroyed(&mut self, window_id)`, `on_unregistered(&mut self)` | Release one document’s resources on teardown and the whole service’s resources on removal or replacement. |

`ServiceHandler` requires `Send`. A registered implementation also needs
`'static`. Give it owned state or a handle to the host component that owns the
device. A UI confined to the main thread can take requests over a channel and
return results through a captured endpoint.

Here is a read handler for a host with a fixed palette. It echoes the request
ID, supplies all three required theme colors and ignores other messages.
The direct test exercises only the handler. Use `create_theme_service` when
the palette can change and applets with theme access need updates.

```rust
use kehto_runtime::{ServiceDescriptor, ServiceHandler};
use serde_json::{Value, json};

struct FixedTheme;

impl ServiceHandler for FixedTheme {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1.0.0")
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] != "theme.get" {
            return;
        }
        let Some(id) = message["id"].as_str() else { return };
        send(json!({
            "type": "theme.get.result",
            "id": id,
            "theme": {
                "colors": {"background": "#111111", "text": "#ffffff", "primary": "#70aaff"}
            }
        }));
    }
}

let mut replies = Vec::new();
let request = json!({"type": "theme.get", "id": "palette"});
FixedTheme.handle_message("reader", &request, &mut |value| replies.push(value));
assert_eq!(replies.len(), 1);
assert_eq!(replies[0]["id"], "palette");
assert_eq!(replies[0]["theme"]["colors"]["primary"], "#70aaff");
```

## Keep deferred work tied to its caller

The borrowed `send` callback expires when `handle_message` returns. Port a
Promise-based handler in this order.

1. Before starting work, take `context.endpoint(window_id)`. If it returns
   `None`, the source is gone. Copy the validated request fields you need.
2. For an operation subject to approvals, call
   `context.authorize_with_signal(window_id, operation, &requirements)`.
   Check the returned signal’s `aborted()` before each delayed side effect.
3. For an admitted request, queue its correlated result with
   `endpoint.reply(message)`. For an unsolicited event, use
   `endpoint.push(message)` or `endpoint.push_with_signal(message, &signal)`.
   A false return means the message was refused. Looking up the same window
   again could deliver it to a different document.
4. Drive `runtime.poll()` in the host loop. A handler with its own event
   queue can implement `drain_messages`. Remove retired registrations from
   that queue before a window ID is reused.

Keep extension declarations in the handler and the exposed domain list in
the host. Registering a service cannot inject a browser binding. The
[runtime migration](./RUNTIME-MIGRATION.md) covers the registration token and
the host’s final delivery check.

## Choose a reference service

| Web factory | Rust factory or provider | Where the host plugs in |
| --- | --- | --- |
| `createIdentityService(options)` | `create_identity_service(IdentityServiceOptions)` | `IdentityServiceOptions::new` takes a public-key provider. Add profile, list and relay reads as needed. |
| `createThemeService(options)` | `create_theme_service(ThemeServiceOptions)` | Keep a clone to call `publish_theme` after registration. |
| `createMediaService(options)`, `createBrowserMediaBridge()` | `create_media_service(MediaServiceOptions)`, `HostMediaBridge` | Supply your platform’s controls. The default supports applet-owned playback. Shell-owned playback needs a `MediaPlaybackBackend`. |
| `createNotifyService(options)` | `create_notify_service(NotifyServiceOptions)` | Register this handler under `notify`. Configure presentation and permission hooks. |
| `createNotificationService(options)` | `create_notification_service(NotificationServiceOptions)` | Keep a host-side history and pass its `notify_options()` to the wire service. |
| `createRelayPoolService(options)` | `create_relay_pool_service(pool)` | Implement `RelayPoolServiceOptions` and register the handler under `relay`. |
| `createCacheService(options)` | `create_cache_service(cache)` | Implement `CacheServiceOptions` for local reads and writes. The wrapper consumes internal relay messages. |
| `createCoordinatedRelay(options)` | `create_coordinated_relay(CoordinatedRelayOptions::new(pool, cache))` | Pass the two backends and register the combined handler once under `relay`. |

If your older host still has a signer or audio service, move signing and
encryption to the host’s relay signer and playback to [media sessions](../media.md).
The current applet API has no general-purpose signing endpoint. The Rust host
also supplies the platform integration behind browser-specific helpers.

### Keep notification history in the host

The old history operations `notify.create`, `notify.list` and `notify.read`
have no NAP-NOTIFY contract. Use `notify.send` from the applet and call
`list` or `mark_read` on the host’s notification center. The first request
can also produce `notify.controls`, so find the result by type and ID.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use kehto_services::{
    NotificationServiceOptions, create_notification_service, create_notify_service,
};
use serde_json::json;

let inbox = create_notification_service(NotificationServiceOptions::default());
let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..RuntimeAdapter::default()
});
runtime.register_service("notify", create_notify_service(inbox.notify_options()));

let entry = SessionEntry::new("chat", "messages", "a".repeat(64)).with_domains(["notify"]);
assert!(runtime.grant(&entry.identity(), "notify:send"));
let token = runtime.register_session(entry);
let sent = runtime.handle_bound_message(&token, &json!({
    "type": "notify.send", "id": "n1", "title": "New message"
}));
let result = sent.iter().find(|delivery| {
    delivery.message["type"] == "notify.send.result" && delivery.message["id"] == "n1"
}).unwrap();
let id = result.message["notificationId"].as_str().unwrap();
assert!(inbox.mark_read("chat", id));
assert!(inbox.list("chat")[0].read);
assert!(runtime.destroy_bound_window(&token));
assert!(inbox.list("chat").is_empty());
```

### Preserve the relay destination

A request with an explicit `relay` must stay on that destination. The
coordinated handler bypasses unscoped cache reads and tier selection in
that case. For ordinary subscriptions it merges cached and live events,
deduplicates event IDs and emits one end-of-stored-events marker.

A custom service implements [`RelayPlanningServiceHandler`](/api/kehto_runtime/trait.RelayPlanningServiceHandler.html).
Return `Some(self)` from `ServiceHandler::relay_planner` so the runtime can
check for a planner and executor before it asks for approval or signs a publish.
Port `planRelayOperation` to `plan_relay_operation`. The asynchronous form
`plan_relay_operation_async` returns an optional `RelayPlanPoller`.
Use the approved destinations in `execute_relay_operation` and check the
supplied signal before each effect. Recomputing a relay tier after approval can send
a publish to a different server. Test a change of tier between planning and
execution, and verify a failed publish leaves the cache unchanged.

From the workspace root, run
`cargo test -p kehto-services --test host --test relay_pool --test relay_web`.
The [service guide](../how-tos/register-service.md) covers registration in a
host. The [compatibility register](../compatibility.md) tracks retained web
behavior and diagnostics.

[Services package](../packages/services.md) · [Migration guides](./index.md)
