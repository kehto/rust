# Add a reference service

Use `kehto-services` when a domain already has the wire handling you need. Keep a handle to the provider if the host will change its state later.

## Send a live theme update

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use kehto_services::{Theme, create_theme_service};

let mut host = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..Default::default()
});
let theme = create_theme_service(Theme::new("#fffef9", "#152f29", "#206349"));
host.register_service("theme", theme.clone());
let applet = SessionEntry::new("desk", "trail-kit", "fixture").with_domains(["theme"]);
host.grant(&applet.identity(), "theme:read");
let token = host.register_session(applet);

theme.publish_theme(Theme::new("#fffaf4", "#472d25", "#a94e32"));
let updates = host.drain_deliveries();
assert_eq!(updates.len(), 1);
assert_eq!(updates[0].token, token);
assert_eq!(updates[0].message["type"], "theme.changed");
assert_eq!(updates[0].message["theme"]["colors"]["primary"], "#a94e32");
host.unregister_service("theme");
assert!(!host.has_service("theme"));
```

The test supplies a session explicitly. In [a browser shell](./webviews.md), let the bridge own registration and use `bridge.drain_deliveries()` to recover each destination frame. The applet's `theme.onChanged` callback receives the update.

## Choose a provider

| Need | Supply |
| --- | --- |
| Current account | An identity provider with only the account data you intend to reveal |
| Relay traffic | A transport, relay selection policy and host-side signing for the appropriate operations |
| Local files | A provider that confines paths and honors grant, byte and handle limits |
| Controller state | A [gamepad reader](../gamepad.md) and the host's current focus and visibility |
| Playback | A [media backend](../media.md) with a lifecycle independent of the applet |

An absent device or denied prompt needs a real error path. Exercise the same cases with [deterministic mocks](../packages/mocks.md) before connecting a provider that performs irreversible work. Review [the service catalog](../packages/services.md) and each domain's [contract revision](../reference/protocols.md).
