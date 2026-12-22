# kehto-mocks

Test a Kehto host with seeded accounts, events, devices and transfers.
A shell can open a mock serial port, receive a frame, then lose the port
when the applet reloads. The same test runs offline, without hardware,
provider credentials or a background task.

Mocks implement `kehto_runtime::ServiceHandler`. Register one beside real
services, or build an environment whose social domains see the same events.
The [Rust API](https://kehto.github.io/rust/api/kehto_mocks/index.html)
lists each factory and control.

## Install

From your Rust project, add the development dependencies used below.
Set `KEHTO_RUST` to the root of your local checkout.

```sh
cargo add --dev --path "$KEHTO_RUST/crates/mocks"
cargo add --dev --path "$KEHTO_RUST/crates/runtime"
cargo add --dev serde_json
```

## Quick start

Drive a single handler synchronously. The window ID identifies the caller.
The mock clock controls when delayed messages arrive.

```rust
use kehto_mocks::{MockOptions, create_mock_theme_service};
use serde_json::json;

let theme = create_mock_theme_service(MockOptions {
    latency_ms: 25,
    ..Default::default()
});
let request = json!({"type": "theme.get", "id": "first"});
assert!(theme.dispatch("panel", &request).is_empty());
let replies = theme.mock.advance_by(25);
assert_eq!(replies[0].message["id"], "first");
theme.set_theme("light").unwrap();
assert_eq!(theme.mock.sent()[1].message["type"], "theme.changed");
```

For a host integration test, share the storage adapter and bind a session.
Registration installs handlers. The host chooses each session's grants.
This example uses a synthetic artifact hash.

```rust
use kehto_mocks::{MockOptions, create_mock_nap_environment};
use kehto_runtime::{RuntimeAdapter, SessionEntry, create_runtime};
use serde_json::json;

let env = create_mock_nap_environment(
    MockOptions::default().with_domains(["relay", "identity"]).with_seed(7),
);
let mut runtime = create_runtime(RuntimeAdapter {
    state_persistence: Box::new(env.state_persistence.clone()),
    ..Default::default()
});
env.register(&mut runtime);
let tab = runtime.register_session(
    SessionEntry::new("tab", "reader", "a".repeat(64))
        .with_domains(["identity"]),
);

let identity = env.get("identity").unwrap();
let request = json!({"type": "identity.getPublicKey", "id": "who"});
let before = runtime.handle_bound_message(&tab, &request);
identity.sign_in("bob");
let changes = runtime.drain_deliveries();
assert_eq!(changes[0].message["type"], "identity.changed");
assert_ne!(changes[0].message["pubkey"], before[0].message["pubkey"]);
runtime.destroy_window("tab");
env.reset_all();
```

Use a verified manifest key and artifact hash for storage tests. A production
host also verifies the message source and enforces its own permission policy.
Standalone `dispatch` bypasses runtime authorization.

`create_mock_state_persistence()` returns an empty adapter. Pass existing
scoped host records to `MockStatePersistence::new` for a seeded test.
`storage.mock.state()` returns a snapshot for assertions and
`storage.mock.reset()` restores the seed across all clones. Keep snapshots
on the host because one backing store may hold several applets' data.

## Controls

| Member | What it returns or changes |
| --- | --- |
| `mock.state()` | A snapshot of the current service state. |
| `mock.routes()` | Exact inbound message names. |
| `mock.calls()` | Dispatches received since reset, including requests that produced no reply. |
| `mock.sent()` | Accepted replies and pushes in delivery order, including each recipient. |
| `mock.now()` | Current virtual time in milliseconds. |
| `mock.advance_by(ms)` | Advances this service's virtual clock and returns newly delivered messages. |
| `mock.reset()` | Cancels timers and subscriptions, clears the call count and deliveries, and restores the seed. |
| `mock.runtime()` | The runtime context while the handler is registered. |

Compare `mock.calls()` before and after a denied request to verify that the
runtime stopped it before dispatch. This also works for one-way messages
such as `keys.forward`. Replies and unsolicited events never raise the count.

Cloned handlers share their controls. During standalone dispatch, the return
value includes all immediate messages to the caller. Inspect `mock.sent()`
to see what other windows received. With a runtime, call `drain_deliveries()`
after advancing time or invoking a control outside a request.

Use `MockOptions::with_domains` to select services. The `except` list wins.
Supply fixture options with `with_override("media", json!({"tickMs": 500}))`.
Overrides use the web option names. Set `serial_echo` to a Rust function for
custom serial loopback. The CVM factory `try_create_mock_cvm_service` reports
invalid timeout settings before registration.

`create_mock_nap_services(entries, options)` instantiates selected registry
entries with independent stores unless you provide one.
`create_mock_nap_environment(options)` shares one store across relay, outbox,
count, identity, common and lists. Its `reset_all()` clears its storage adapter
and restores the store it created. A store supplied by the caller survives
reset.

### Relay planning

The relay mock exposes a planner and an executor together through
`ServiceHandler::relay_planner()`. It reads and writes the in-memory store.
A relay hint filters recorded observations without opening a socket.
The executor rejects network destinations. Cancelling the approval signal
before dispatch leaves `mock.calls()` unchanged. Cancelling later suppresses
remaining callbacks, delayed replies and live events for that operation.
Closing or replacing a relay or outbox subscription clears queued messages
for that window and subscription ID. Other readers keep their own schedules.

## Custom handlers

Use `define_mock_service` with a `MockServiceDefinition`. Set `routes` to
the exact message names your handler accepts. The default `Extension` kind
declares these requests to the runtime. Choose `MockDomainKind::Service` for
a built-in runtime domain. `capabilities` and `pushes` carry the permission
requirements for incoming requests and unsolicited messages.

Supply `initial_state` or use `state_factory` to rebuild it from the seed
after a reset. The `on_registered`, `on_unregistered`, `on_window_destroyed`
and `on_capability_revoked` hooks receive mutable access to this state.
Use `reply`, `fail_with` and `push` to honor simulated latency. The raw
`send` callback returns a frame immediately and skips the mock delivery log.

## Named fixtures

Import `MOCK_ACCOUNTS`, `MOCK_RELAY_URLS`, `MOCK_WORKER_LIMITS` or
`LINUX_DISTROS` to share the same data as the web tests. The named entries
borrow their records from `MOCK_NAP_REGISTRY`. Use `RELAY_MOCK_ENTRY.create(options)`
for a standalone relay and `RELAY_SPEC_REF.sha` to inspect the protocol pin.
Use `find_mock_domain(name)` when the domain is selected at runtime.

## Host helpers

Use `create_mock_loopback_network` to test text frames with an explicit
list of allowed URL origins. Each successful `open` creates an independent
echo queue. Closing a socket clears unread frames and preserves send history.
All traffic stays in memory. This helper never grants applet network access.

`is_mock_worker_data` validates raw JSON text or bytes at a host boundary.
Rust callers with a `serde_json::Value` already hold valid `MockWorkerData`.
The worker checks limits in UTF-8 bytes and reserves request IDs until
delivery. Oversized output emits one error and one terminal event. Policy
revocation closes live workers and retains their IDs until the window closes.

## Domains

The registry tracks 38 service factories and 226 inbound routes. It also
records three domains handled by the shell, runtime or persistence adapter.
For a row named `relay`, the standalone factory is
`create_mock_relay_service`. Extension handlers declare their routes and pushes
explicitly. A host must still grant the domain and supply any applet binding
it needs. See [protocol revisions](https://kehto.github.io/rust/reference/protocols.html)
for the bundled browser bindings.

<!-- domain-table:start -->
| Domain | Kind | Routes | NAP revision | Controls or host component |
| --- | --- | ---: | --- | --- |
| `ble` | service | 7 | PR 62 @ `b46b86913` | `ble_notify`, `ble_disconnect` |
| `blossom` | extension | 13 | PR 71 @ `5e74daa48` | `mock.state()["serverList"]` |
| `capture` | extension | 6 | PR 94 @ `438b37612` | `capture_user_stop`, `capture_user_discard`, `capture_expire`, `capture_lose_device` |
| `catalog` | extension | 1 | PR 95 @ `1020ae538` | `set_default` |
| `common` | service | 8 | PR 67 @ `8cd0eae85` | `sign_in`, `sign_out` |
| `config` | service | 5 | PR 14 @ `bed9cb5b1` | `commit` |
| `count` | service | 1 | PR 69 @ `9353a0c6c` | `fail_next` |
| `cvm` | service | 7 | PR 31 @ `28cf1bdb5` | `emit_notification`, `emit_server_request` |
| `display` | extension | 2 | PR 97 @ `2c2e1b5ca` | `display_pixel_at` |
| `dm` | service | 6 | PR 74 @ `2c4e4423f` | `receive_dm`, `set_available` |
| `fs` | service | 14 | PR 88 @ `bd1b9e912` | `set_next_pick`, `read_file`, `write_file` |
| `gamepad` | service | 2 | PR 130 @ `0b28f77e3` | `gamepad_press`, `gamepad_release`, `gamepad_set_axes`, `gamepad_set_focus` |
| `git` | extension | 10 | PR 137 @ `a73bf8de1` | `GitObjectStore`, `seed_distro_notes_repo` |
| `hashtree` | extension | 17 | PR 73 @ `67997706a` | `advance_job`, `fail_job`, `set_next_pick` |
| `identity` | service | 9 | master @ `005a70fd3` | `sign_in`, `sign_out` |
| `inc` | runtime-owned | — | master @ `005a70fd3` | Runtime channel router |
| `intent` | service | 3 | master @ `005a70fd3` | `bind_window`, `set_default` |
| `keys` | service | 3 | PR 9 @ `f3292a154` | `press_key`, `rebind` |
| `link` | service | 1 | PR 53 @ `100e5c939` | `mock.state()["records"]` |
| `lists` | service | 3 | PR 68 @ `7cf00cdb7` | `sign_in`, `sign_out` |
| `location` | extension | 4 | PR 125 @ `24d2039cf` | `location_advance`, `location_set_visible`, `location_revoke` |
| `media` | service | 6 | PR 10 @ `7806f4385` | `tick`, `command`, `retire`, `remove_torrent_job` |
| `motion` | extension | 3 | PR 124 @ `3069a9452` | `motion_emit_sample`, `motion_set_focus`, `motion_revoke` |
| `navigation` | extension | 2 | PR 126 @ `9a4b179ea` | `view`, `back`, `forward`, `revisit`, `timeout_revisit` |
| `notify` | service | 5 | PR 11 @ `67877ef6c` | `interact` |
| `nzb` | extension | 7 | PR 136 @ `3a426fe43` | `advance` |
| `outbox` | service | 6 | PR 32 @ `8865f73d5` | `inject`, `close_subscription` |
| `pow` | extension | 8 | PR 39 @ `d85b4252f` | `advance` |
| `relay` | service | 5 | PR 2 @ `9f30b3505` | `inject`, `close_subscription` |
| `resource` | service | 4 | PR 80 @ `ae5b9c64a` | `resolve` |
| `serial` | service | 3 | PR 61 @ `0c6e88ab8` | `serial_receive`, `serial_disconnect` |
| `shell` | runtime-owned | — | master @ `005a70fd3` | Host environment and readiness |
| `soulseek` | extension | 14 | PR 135 @ `892ed8d49` | `advance`, `set_read_authorization`, `set_account_state` |
| `storage` | adapter | — | PR 3 @ `4f4cf0ca7` | `create_mock_state_persistence` |
| `system` | extension | 8 | PR 64 @ `43a112db9` | `set_error` |
| `theme` | service | 1 | master @ `005a70fd3` | `set_theme` |
| `torrent` | extension | 17 | PR 72 @ `bc99787e3` | `advance` |
| `upload` | service | 3 | PR 33 @ `f5cc981e5` | `advance_upload`, `fail_upload` |
| `value` | extension | 3 | PR 30 @ `e468764d9` | `approve_next`, `settle`, `fail_transfer` |
| `webrtc` | service | 4 | PR 59 @ `fb4dd6f0e` | `webrtc_peer_answer`, `webrtc_peer_message`, `webrtc_peer_bytes`, `webrtc_peer_leave` |
| `worker` | extension | 5 | PR 107 @ `597ce9932` | `emit_message`, `crash` |
<!-- domain-table:end -->

## Fixture limits

- Signatures, account keys, CEP-15 selectors, HashTree keys and file labels
  are synthetic. Tests can check message handling without making a payment,
  opening a socket, starting a miner, running applet code or reading a device.
  Transfer fixtures use Linux distribution images. HashTree also checks the
  actual bytes against a separate SHA-256 digest.
- The native test transport uses JSON byte arrays for binary frames and
  artifacts. Resource requests retain the format required by NAP-RESOURCE.
  Capture simulates consent, retention and expiry. Media uses a simulated
  player, including the optional [torrent selector](https://github.com/napplet/naps/blob/8ea49c337cf3c36c3fb5d8cd0819dc21b4f688b2/naps/NAP-MEDIA.md).
- Current draft rules apply when the pinned web mock differs. Examples include
  cross-window shortcut conflicts, window-scoped HashTree pins, device handle
  ownership and endpoint-specific worker termination. `worker.send` has no
  reply. The worker fixture accepts JSON data and rejects opaque workers.
- The tracked protocol set excludes the web CLASS, CONNECT and LLM fixtures.
  Email, neighbor and WebMCP have no handlers in this registry.

## Verify the fixtures

Run the Rust tests from the workspace root. They replay the checked-in
requests, controls and responses against the Rust handlers.

```sh
cargo test --locked -p kehto-mocks
```

To compare all captures with a clean, built
[kehto/web checkout](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d),
set `KEHTO_WEB` to its root. The [parity guide](https://kehto.github.io/rust/parity.html)
covers setup and revision changes.

```sh
node scripts/parity.mjs check "$KEHTO_WEB"
```

For a registry change, run `node crates/mocks/scripts/capture.mjs "$KEHTO_WEB"`
to regenerate the registry, domain table, seed data and core scenarios.
Each domain group's capture script under `crates/mocks/scripts` owns its
additional transcripts. Review changed messages against the pinned contract
before accepting the new fixtures.
