# Drive the runtime without a UI

A service can run before you choose a webview. This exercise creates a trusted test session, asks for a theme and replaces the session while keeping the same window name. The old token must stop working.

## 1. Add the dependencies

From a Rust project, point Cargo at your checkout.

```sh
cargo add --path /path/to/kehto-rust/crates/runtime
cargo add --path /path/to/kehto-rust/crates/services
cargo add serde_json
```

## 2. Route a request

Use a restrictive policy. The fixture identity below is local test data. In a real browser host, let [the bridge](./minimal-host-shell.md) create the session from a verified document and the first valid channel handoff.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use kehto_services::{Theme, create_theme_service};
use serde_json::json;

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..Default::default()
});
let theme = create_theme_service(Theme::new("#1a1a2e", "#e0e0e0", "#6c3ce0"));
runtime.register_service("theme", theme.clone());

let reader = SessionEntry::new("tab", "trail-kit", "fixture").with_domains(["theme"]);
runtime.grant(&reader.identity(), "theme:read");
let token = runtime.register_session(reader.clone());
let request = json!({"type": "theme.get", "id": "t1"});
let replies = runtime.handle_bound_message(&token, &request);

assert_eq!(replies.len(), 1);
assert_eq!(replies[0].token, token);
assert_eq!(replies[0].message["type"], "theme.get.result");
assert_eq!(replies[0].message["id"], "t1");
assert_eq!(replies[0].message["theme"]["colors"]["primary"], "#6c3ce0");

let replacement = runtime.register_session(reader);
assert!(!runtime.is_current(&token));
assert!(runtime.handle_bound_message(&token, &request).is_empty());
assert!(!runtime.destroy_bound_window(&token));
assert!(runtime.destroy_bound_window(&replacement));
```

The NAP request contains an operation and a correlation ID. Transport code supplies the token. A message field such as `windowId` cannot select the source. When sending a delivery, only its `message` belongs on the port. The other fields tell the host where it goes.

## 3. Drive events and shutdown

Services may enqueue events between requests. For example, the host can call `theme.publish_theme(next)` when the user changes a preference. Drain on your event loop after each callback. A deferred result can address another recipient, so route the whole batch. After a wait, require `runtime.is_current(&delivery.token)` and `!delivery.is_revoked()` before sending. If you encode the response early, keep `delivery.lease()` and the token for that last check.

Use `destroy_bound_window` on close. It cannot remove a replacement by accident. Use `runtime.destroy()` for host shutdown. Let your transport cancel pending reads, close its private ports and dispose of the corresponding view.

For custom logic, [write a handler](../how-tos/register-service.md). If a service uses the network, read [scoped approvals](../firewall-approvals.md) before attaching a provider.
