# Port a web runtime to `kehto-runtime`

Keep the applet’s JSON messages unchanged. Move the host’s source lookup,
service registration and delivery loop into Rust. In the web runtime,
`sendToNapplet` delivers a reply while the runtime is handling a message. The
Rust host gets a list of deliveries and decides how to transport each one.

If you use `@kehto/shell` to own the iframe, follow the
[shell migration](./SHELL-MIGRATION.md) for registration and delivery. A bridge
owns those steps for its documents. This guide also covers hosts that drive
the runtime directly.

## Replace the host hooks

| Web call or field | Rust equivalent | Host responsibility |
| --- | --- | --- |
| `createRuntime(hooks)` | `create_runtime(RuntimeAdapter { .. })` | Select persistence, policy, services and relay providers when creating the runtime. |
| `sessionRegistry.register(windowId, entry)` | `runtime.register_session(entry) -> SessionToken` | The entry carries the window ID. Keep the token with the trusted transport. |
| `sessionRegistry.getEntryByWindowId(id)` | `runtime.session_registry().get_entry_by_window_id(id)` | Returns `Option<&SessionEntry>`. The runtime owns mutations to its registry. |
| `handleMessage(windowId, msg)` | `runtime.handle_bound_message(&token, &msg) -> Vec<Delivery>` | Decode the message into a `serde_json::Value`. Use the token captured for that document. |
| `sendToNapplet(windowId, msg)` | Each `Delivery` carries `window_id`, `token` and `message`. | Require `runtime.is_current(&delivery.token)` and `!delivery.is_revoked()` at an asynchronous handoff. Send only `message` to that token’s transport. |
| `registerService(name, handler)` | `runtime.register_service(name, handler)` | The handler implements `ServiceHandler` and moves into the runtime. |
| `hasService(name)`, `unregisterService(name)` | `runtime.has_service(name)`, `runtime.unregister_service(name)` | A registered handler still needs a matching domain grant. |
| `injectEvent(topic, payload)` | `runtime.inject_event(topic, &payload) -> Vec<Delivery>` | Forward matching deliveries from the local relay buffer. |
| `getIncEndpointId(windowId)` | `runtime.get_inc_endpoint_id(id) -> Option<String>` | Use an opaque live address for INC channels. |
| `destroyWindow(windowId)` | `runtime.destroy_bound_window(&token) -> bool` | A late close from an old document cannot tear down its replacement. |
| `destroy()` | `runtime.destroy()` | Shut down the runtime. Create a fresh one to resume service. |

Drive `runtime.poll()` from your event loop even when the applet is idle.
It collects deferred service replies, pushes and relay work. A call to
`handle_bound_message` may return several recipients’ deliveries. Routing all
of them back to the source window would expose other applets’ messages.

## Exercise a replacement with the same window ID

This direct-runtime test uses a fixture manifest key and digest. A live host
derives both from the [verified publication](./NIP-5D-EVENT-SCHEMA.md).
The first document saves a value. Its replacement keeps the storage namespace
and gets a fresh token.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use serde_json::json;

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..RuntimeAdapter::default()
});
let entry = SessionEntry::new("tab", "feed", "d".repeat(64))
    .with_manifest_key(format!("nip5d:35129:{}:feed", "a".repeat(64)))
    .with_instance_id("left-pane")
    .with_domains(["storage"]);
let identity = entry.identity();
assert!(runtime.grant(&identity, "state:read"));
assert!(runtime.grant(&identity, "state:write"));

let first = runtime.register_session(entry.clone());
assert!(runtime.is_current(&first));
let save = json!({
    "type": "storage.set", "id": "save", "scope": "instance",
    "key": "filter", "value": "friends"
});
let reply = runtime.handle_bound_message(&first, &save);
assert_eq!(reply[0].message, json!({
    "type": "storage.set.result", "id": "save", "ok": true
}));

let next = runtime.register_session(entry);
let read = json!({
    "type": "storage.get", "id": "read", "scope": "instance", "key": "filter"
});
assert!(!runtime.is_current(&reply[0].token));
assert!(runtime.handle_bound_message(&first, &read).is_empty());
assert!(!runtime.destroy_bound_window(&first));
let restored = runtime.handle_bound_message(&next, &read);
assert_eq!(restored[0].message["value"], "friends");
assert!(runtime.destroy_bound_window(&next));
```

`runtime.handle_message(window_id, &msg)` looks up the **current** registration.
It is useful for a trusted, synchronous source lookup. Feeding it an old
callback’s window ID could assign that callback to a newly loaded document.

## Separate document identity from user identity

- The host binds a verified document before routing its first request.
  `SessionEntry::new` constructs a record and performs no verification.
  An applet’s `pubkey`, `origin` or `windowId` payload fields cannot establish
  its authority. There is no applet AUTH exchange to replay.
- The NIP-5D session’s `pubkey` may be empty. Use the registration token for
  delivery, `entry.identity()` for the [ACL](./ACL-MIGRATION.md), and the
  manifest key plus the original artifact hash for storage and approvals.
- The connected user’s key belongs to the host. A registered `identity`
  service can answer identity requests. The narrower `RuntimeAdapter::identity`
  callback supplies a public key and relay information for the fallback path.
  Keep signing and encryption with the host’s relay provider.
- Explicitly set `with_domains`. Omitting it allows built-in routes on a
  standalone runtime. Extension domains require explicit exposure. The
  manifest’s required and optional domains describe compatibility and confer
  no grants.

With `RuntimeAdapter::permissions` configured, prepare an interactive launch
with `prepare_admission_for(window_id, &identity, principal, &request)`.
Check the returned `Option` and `admission.is_admitted()` before running code.
Bind the same approved entry with
`register_admitted_session(entry, &admission)` and handle `None` as a failed
bind. Use `cancel_admission(window_id, &admission)` for an abandoned launch.
The [approval guide](../firewall-approvals.md) covers the policy inputs.

## Preserve data and relay behavior

| Web adapter | Rust configuration | Migration check |
| --- | --- | --- |
| `aclPersistence`, `manifestPersistence` | `acl_persistence` and `manifest_persistence` | Use separate host records. Each backend implements `load` and `persist` with `std::io::Result`. |
| `statePersistence` | `state_persistence: Box<dyn StatePersistence>` | The default in-memory store lasts for the runtime’s lifetime. Install durable storage for reloads across processes. |
| `relayPool`, `cache`, signer hooks | `relay: create_relay_handler(RelayOptions { .. })` | Supply host adapters or [register a relay service](./SERVICES-MIGRATION.md). Exercise a subscription with an explicit `relay` destination. |

Keep the runtime’s scoped storage keys intact in your backend. For shared
storage, another instance of the same verified manifest and build should see
the write. For `scope: "instance"`, give each concurrent instance a distinct
stable ID. Rust isolates different manifests even if the artifact bytes match.
If an old key cannot be attributed to one verified manifest, keep it out of
the new store until ownership can be established. See the
[recorded storage difference](../parity.md).

For relay subscriptions, keep the correlation `id` and subscription `subId`
distinct. `relay.eose` marks the end of stored events. Send `relay.close` to
end the live subscription. For INC, a channel target comes from a live
endpoint. A manifest name cannot distinguish two open copies.

## Check the port

From the workspace root, run
`cargo test -p kehto-runtime --test runtime --test storage --test inc_parity`.
In the real transport, delay a reply, replace the document, then release the
reply. Verify that the new document receives nothing from the earlier
registration. Finally, test a host push with no inbound request to confirm
your event loop drives `poll()`.

[Runtime package](../packages/runtime.md) · [Migration guides](./index.md)
