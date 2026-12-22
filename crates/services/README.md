# kehto-services

Give an applet access to a host feature one domain at a time. Kehto handles
the wire messages, checks the caller through `kehto-runtime` and releases
resources when the window closes. Your shell supplies the account, device,
storage or network connection behind each handler.

This crate is the Rust counterpart of
[`@kehto/services`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/services).
It works with a native event loop or a webview bridge. You can mix its
handlers with your own implementations of `kehto_runtime::ServiceHandler`.

## Quick start

From your Rust app, add the runtime and services from a local checkout.

```sh
cargo add --path /path/to/kehto-rust/crates/runtime
cargo add --path /path/to/kehto-rust/crates/services
```

This example registers a theme and grants one test window permission to
read it. Keep a clone so the host can send updates after registration.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use kehto_services::{Theme, create_theme_service};

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..Default::default()
});
let theme = create_theme_service(Theme::default());
runtime.register_service("theme", theme.clone());

let reader = SessionEntry::new("desk", "reader", "a".repeat(64)).with_domains(["theme"]);
runtime.grant(&reader.identity(), "theme:read");
let token = runtime.register_session(reader);

theme.publish_theme(Theme::new("#fffaf2", "#342c21", "#aa4038"));
let updates = runtime.poll();
assert_eq!(updates.len(), 1);
assert_eq!(updates[0].token, token);
assert_eq!(updates[0].message["type"], "theme.changed");
assert_eq!(updates[0].message["theme"]["colors"]["primary"], "#aa4038");
```

For untrusted applets, bind a verified artifact to each session and configure
[scoped approvals](https://kehto.github.io/rust/firewall-approvals.html).
Route messages using the token for that document. A window name can be reused.
Schedule `runtime.poll()` in your host loop to collect callbacks and deadlines.
`RuntimeAdapter.on_deliveries_pending` lets background work wake the loop.

## Choose a service

Register a handler under its wire domain. For example, use `"media"` for
`create_media_service`. All factories are available at the crate root.

| Domain | Factory | Host responsibilities |
| --- | --- | --- |
| `identity` | `create_identity_service` | Select the account and limit what the applet can read. |
| `theme`, `config`, `keys` | `create_theme_service`, `create_config_service`, `create_keys_service` | Supply colors, edit applet settings and route available shortcuts. |
| `notify` | `create_notify_service` | Present messages and handle user actions and OS permissions. |
| `media` | `create_media_service` | Route controls and optionally supply a shell player. |
| `relay` | `create_relay_pool_service` or `create_coordinated_relay` | Choose relay connections and optionally add a cache. |
| `count`, `outbox` | `create_count_service`, `create_outbox_service` | Count matches and plan reads and publishes. |
| `common`, `lists`, `dm` | `create_common_service`, `create_lists_service`, `create_dm_service` | Own signing, list storage, encrypted messaging and relay choices. |
| `link`, `intent` | `create_link_service`, `create_intent_service` | Approve destinations and select verified handlers. |
| `fs`, `resource`, `upload` | `create_fs_service`, `create_resource_service`, `create_upload_service` | Confine file access, classify bytes and approve transfer destinations. |
| `gamepad`, `serial`, `ble`, `webrtc` | `create_gamepad_service`, `create_serial_service`, `create_ble_service`, `create_webrtc_service` | Provide focus, selection, transport and device access. |
| `cvm` | `create_cvm_service` | Select servers, approve tools and provide a ContextVM transport. |

## Combine host components

A shell can keep its own notification history and use it to present
`notify.send` requests. The registry stays in the host. The registered
handler speaks NAP-NOTIFY.

```rust
use kehto_runtime::Runtime;
use kehto_services::{
    NotificationServiceOptions, create_notification_service, create_notify_service,
};

let inbox = create_notification_service(NotificationServiceOptions::default());
let mut runtime = Runtime::default();
runtime.register_service("notify", create_notify_service(inbox.notify_options()));

let item = inbox.create("reader", "Download complete", "Chapter one");
assert_eq!(inbox.list("reader").len(), 1);
assert!(inbox.dismiss("reader", &item.id));
```

For relays, `create_coordinated_relay` accepts a `CacheServiceOptions`
backend or an existing `kehto_runtime::CacheAdapter`. To use a service
backend in the runtime’s fallback relay, wrap it with
`create_cache_service` and pass it to `RelayOptions.cache`. An explicit
relay hint targets that relay. A cached event from another relay cannot
satisfy it. Use `create_relay_pool_outbox_router` to plan destinations
before asking for approval.

Register `create_relay_pool_service` or `create_coordinated_relay` under
`relay`. Both expose `RelayPlanningServiceHandler` through
`ServiceHandler::relay_planner`. If you wrap a handler, forward that method
so the runtime can verify it has both a planner and an executor before
signing a publish. The executor receives the approved destinations and an
`ApprovalSignal`. Keep that signal with every pending subscription.

For direct messages, select NIP-17, NDR or Cordn in the host. NDR accepts
one recipient per send. Cordn requires an authenticated client or a host
message codec. For ContextVM, `create_nostr_cvm_transport` accepts a host
relay pool. The service isolates client keys by endpoint and server.
Payment consent leaves settlement to the host.

## Test and extend

Run `cargo test --locked -p kehto-services` from the workspace. The tests
include recorded Kehto Web messages and exercise revocation, late callbacks
and window replacement. See the [compatibility register](COMPATIBILITY.md)
for migration warnings and their removal conditions.

[Service guide](https://kehto.github.io/rust/packages/services.html) ·
[Rust API](https://kehto.github.io/rust/api/kehto_services/index.html) ·
[Media](https://kehto.github.io/rust/media.html) ·
[Gamepads](https://kehto.github.io/rust/gamepad.html) ·
[Host model helpers](https://kehto.github.io/rust/llm.html)
