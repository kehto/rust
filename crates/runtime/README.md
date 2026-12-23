# kehto-runtime

Run Nostr applets from a Rust host. Give the runtime a verified document, the
interfaces it may use and the services you want to provide. It checks each
incoming JSON message and returns the replies and pushes to deliver.

The runtime has no UI or transport dependency. Use `kehto-shell` for the
iframe, prelude and port lifecycle, or bind a different trusted transport to
the same Rust API. NIP-5D and several NAPs are drafts. This crate is alpha.

## Install

Set `KEHTO_RUST` to the path of your checkout. In your host project, run

```sh
cargo add --path "$KEHTO_RUST/crates/runtime"
cargo add serde_json
```

## Quick start

This host exposes one interface and grants one capability. It reads a missing
storage key, closes the document and rejects a late message. The catalog key
and digest come from a test fixture. For a live document, use `kehto-nip` to
verify the signed manifest and artifact bytes before constructing the entry.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, SessionEntry, create_runtime};
use serde_json::json;

fn main() {
    let mut runtime = create_runtime(RuntimeAdapter {
        acl_default_policy: DefaultPolicy::Restrictive,
        ..RuntimeAdapter::default()
    });
    let entry = SessionEntry::new(
        "tab-1",
        "my-napplet",
        "186ea5fd14e88fd1ac49351759e7ab906fa94892002b60bf7f5a428f28ca1c99",
    )
    .with_manifest_key("nip5d:35129:79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798:my-napplet")
    .with_domains(["storage"]);
    assert!(runtime.grant(&entry.identity(), "state:read"));
    let token = runtime.register_session(entry);

    let query = json!({"type": "storage.get", "id": "r1", "key": "filter"});
    let replies = runtime.handle_bound_message(&token, &query);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].token, token);
    assert_eq!(replies[0].message, json!({
        "type": "storage.get.result", "id": "r1", "value": null
    }));

    assert!(runtime.destroy_bound_window(&token));
    assert!(runtime.handle_bound_message(&token, &query).is_empty());
}
```

## Bind a document

Keep the `SessionToken` with the host transport. Each registration issues a
fresh token, even when a tab reloads the same artifact. Pass that token to
`handle_bound_message`. The shorter `handle_message(window_id, &message)`
looks up the **current** registration, so use it only for a trusted,
synchronous lookup. A window ID supplied by an applet carries no authority.

- Set `with_domains` to the interfaces actually exposed to this document.
  An empty set grants none. Omitting it enables the standalone runtime's
  built-in routes. The optional `shell.ready` exchange belongs to the shell.
- Deliver each `Delivery.message` to its own destination. One call can return
  messages for several windows. Before asynchronous handoff check both
  `runtime.is_current(&delivery.token)` and `!delivery.is_revoked()`, then
  match the token to the destination port. Keep the token and host window ID
  private. Keep `delivery.lease()` with an encoded payload if a UI queue
  separates it from the Rust delivery. A later grant never revives a revoked
  response. The shell bridge combines these checks in `can_deliver`.
- Drive `runtime.poll()` when the applet is idle. Set
  `RuntimeAdapter.on_deliveries_pending` to wake the event loop when a
  service queues work. It may run on another thread. Schedule a poll and
  return without locking or re-entering the runtime.
- Use `is_live` only for teardown decisions. During a busy policy check the
  document stays live while `is_current` refuses dispatch. For hosts with
  concurrent policy checks, call `try_handle_bound_message`. Retry only
  `Err(ApprovalFailure::Busy)`, in order and with the original token. An
  empty success can mean the one-way operation already completed.
- Call `set_pending_update` or `clear_pending_update` with the original token
  to notify `on_pending_update`. Verify a replacement independently before
  registering it. Close one document with `destroy_bound_window` or shut down
  the whole runtime with `destroy`.

## Choose a service

| Interface | Runtime behavior | What the host supplies |
| --- | --- | --- |
| `storage` | Scopes data and enforces a quota | Optional durable `StatePersistence` |
| `inc` | Routes topics and channels between live registrations | Ordered delivery to the intended transports |
| `relay` | Filters events, tracks readers and mediates publication | Approved relay destinations, verified event transport, signing and optional cache |
| `count` | Validates filters and returns a count or a typed error | A count provider |
| `theme`, `identity` | Returns a default theme and empty identity results when no provider is available | Theme or account service, or a public identity hook |
| `keys`, `media`, `notify` | Forwards hotkeys and handles missing backends | Action bindings, playback and notification authority |
| `intent`, `outbox`, `link` | Routes requests and returns domain-specific denials | Navigation, external URL and social routing policy |
| `config`, `common`, `lists`, `dm`, `cvm` | Checks direction, domain and capability before dispatch | Application services |
| `fs`, `resource`, `upload`, `serial`, `ble`, `webrtc`, `gamepad` | Routes to the exact registered service | File, network or device adapters and their access policies |

Use `runtime.register_service(name, handler)` for a `ServiceHandler` from
`kehto-services`, `kehto-mocks` or your own crate. Inspect `list_services`
and `service_descriptor` before offering domains. Removing a service retires
its endpoints. Requests to an explicitly exposed domain can still arrive
after removal. For example, `link.open` then returns `status: "denied"`.
Without a notification backend, permission requests return `granted: false`
and sends return an error.

A handler receives a `ServiceRuntimeContext` when attached. Capture
`context.endpoint(window_id)` before starting asynchronous work. Call
`endpoint.reply` for a response to that authorized request. Use `push` or
`push_with_signal` for events, or `runtime.send_to_eligible_napplet` for a
host push. Preserve the endpoint across callbacks so queued work cannot reach
a replacement document.

Relay services receive the approved destinations and an `ApprovalSignal`
in `execute_relay_operation`. Keep a clone for deferred work. Check it
before opening a connection or publishing an event. Closing a reader,
settling a publish or retiring the provider cancels its signal.

Implement `RelayPlanningServiceHandler` and return `Some(self)` from
`ServiceHandler::relay_planner`. The trait requires both `plan_relay_operation`
and `execute_relay_operation`. A service missing this pair receives no work.
The runtime rejects its request before approval or signing. A cache-only
service can delegate to `execute_local_relay_operation`. This helper checks
for a local plan with an empty destination list and stops on cancellation.

Declare extension requests and pushes by exact type in `message_capabilities`
and `push_capabilities`. Expose the extension explicitly on the session.
Extensions cannot add actions to built-in domains. A host-specific `llm`
service uses this path. Unknown incoming types receive no reply.
`KEHTO_UNRECOGNIZED_MESSAGE_TYPE` warns once per distinct type for up to 16
types per runtime, then emits one final notice.

## Access and storage

`RuntimeAdapter::default()` uses the web runtime's permissive ACL for known
capabilities. For untrusted documents start with `DefaultPolicy::Restrictive`.
Call `grant`, `revoke`, `block` and `unblock` on the runtime so live services
and subscriptions see changes immediately. Enumerate explicit decisions with
`runtime.acl_state().get_all_entries()`. ACL keys combine the verified name
and artifact digest. Scoped permissions and storage also distinguish the full
manifest key, including publisher or signed snapshot ID.

`MemoryStorage` preserves data across remounts in the same runtime.
`snapshot` and `replace` operate on the whole store for all clones. Keep
these host operations and their data off the applet port.
`with_instance_id` selects a stable host slot for instance storage. The
default slot is the window ID. Shared and instance scopes together default to
524,288 bytes per artifact, counting UTF-8 bytes of scoped keys and values.
`set_state_quota` accepts zero through 2⁵³ − 1. Lowering the limit keeps
existing values. Use `cleanup_napp_state` for deliberate removal. Concurrent
stores should implement `set_with_quota` as a transaction.

Use separate persistence records for ACLs, the manifest cache and applet
state. Check `persist_acl()` when a save matters. A failed write leaves the
live policy in force. An unreadable ACL record disables implicit grants and
prevents accidental overwrite. A restrictive default in either the saved
record or the host wins. The manifest cache is advisory.

Use `runtime.observe_persist_errors` for failed state writes and failed
ACL or manifest saves, including writes during shutdown. Each observer
receives the store, operation and backend error. Applet storage failures
include the scoped key. Keep that information private. Reads and quota
denials produce no write notification.

### Scoped approvals and rate limits

Install `RuntimePermissions::new(PermissionAdapter { .. })` in
`RuntimeAdapter.permissions` to require scoped approvals. Use
`prepare_admission_for` before starting a document. Bind the admitted domains
with `register_admitted_session`, or abandon the proof with `cancel_admission`.
For an event-driven UI, drive `begin_document_admission`,
`poll_document_admission` and `answer_document_admission`. Use a host timer
to call `runtime.with_permissions(|p| p.expire_pending())`. Replacing a
permission source closes the old transport.

Services call `authorize_with_signal` before a protected operation. Check
`signal.aborted()` before each side effect and call `signal.cancel()` to
stop that operation. `rate_limiter` and `prompt_rate_limiter` account for
operations and dialogs independently. Use `signal.listen()` to wake a
waiting worker on cancellation. Set `get_focus_context` to report the
actual foreground window at each charge. Scoped approvals supersede the
legacy firewall. The runtime warns once when it uses the migration gate or
ignores legacy inputs.

For a host migrating from the old firewall, `register_consent_handler`
accepts an immediate answer or a deferred decision. To ask from another
thread, retain `event.consent_request()` and return `None`. The UI calls
`request.resolve(allowed)` once. This wakes the host, which applies and
saves the answer on `runtime.poll()` or the next operation. The original
request stays denied. Repeated requests share one unanswered dialog per
applet name. Closing the source or replacing the consent handler retires
the dialog. Getting mutable access through `legacy_firewall()` retires all
unanswered dialogs so a stale answer cannot overwrite a manual policy.

## Local interval processing

[Draft NAP-FLOW](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md)
binds one processor to one verified session. Register `FlowService` under
`flow`, explicitly grant the interface and call `Runtime::flow_command` with
the original `SessionToken`. The host selects a format, a clock and a limit
on outstanding requests. A valid result or cancellation releases capacity.
The withdrawal callback retires handles on the original registration.

The trusted transport validates and hands off opaque values. Pass only
the measured charge and control fields into Rust. Do not send these
commands through JSON service dispatch. Keep inputs, outputs, format
names and signals isolated from other services, including signing and
networking. The Web binding requires [the draft payload and transfer rules](https://github.com/napplet/naps/pull/166)
and pending NIP-5D wire wording. See the [Wasm host](https://github.com/kehto/rust/tree/main/examples/flow-web).

## Relay and INC lifetimes

Register a `relay` service or a `relay-pool` service. If both are present,
`relay` owns the wire until removed. For direct transport, configure
`RelayHandler` with `RelayOptions`. Resolve destinations before opening a
socket. A scoped subscription bypasses shared relay selection and local
replay. Approve each WebSocket origin and enforce host network policy when
connecting. The signer keeps account keys, signs publication templates and
performs encryption. Encrypted publication defaults to NIP-44.

`inject_event` feeds local subscriptions. `ReplayDetector` holds in-flight
publication IDs until commit or release. The default replay window for
committed IDs is 30 seconds. Queries fail after 4,096 unique events by
default. Set `max_query_events` and `max_recent_event_ids` independently.
Revoking `relay:read` closes readers and affected INC channels. Revoking
`relay:write` cancels pending publications.

Set `RuntimeAdapter.get_config_overrides` to read live relay settings.
`replay_window_seconds` applies at the next signed publication check.
`ring_buffer_size` applies at the next local insertion, including an
injected event. An unset field restores its `RelayOptions` value. Shrinking
the ring immediately discards excess history, and zero keeps only live
delivery. These settings leave query and transport budgets unchanged.

For `inc.channel.open` use an opaque live endpoint from `inc.event` or
`get_inc_endpoint_id`. A manifest name cannot address a window. The router
limits each window to 32 channels and each JSON payload to 1 MiB. The runtime
authorizes channel peers at open. Emission, broadcast and close depend on
current channel membership. Even a legacy rate limit cannot suppress them.
Both peers receive their open notice before any terminal close, including
when the host revokes access during a delayed handoff.
The host receives an ordered, in-memory queue. A standalone router that must
observe transport failures can use `IncRuntime::handle_message_with_delivery`.

## Web parity and API reference

The Rust functions follow the web names in snake case. Use
`create_session_registry` for the web session registry, including callers
migrating from `createNappKeyRegistry`. Use
`is_relay_planning_service_handler` to inspect a relay service. A worker
can return a poller from `plan_relay_operation_async` to select destinations
without blocking the host.

### Map a web host to Rust

| Web adapter | Rust integration |
| --- | --- |
| `sendToNapplet`, `isDomainAllowed` | Bind `SessionEntry::with_domains` to the verified transport. Dispatch returns ordered `Delivery` values. |
| `AuthAdapter.getSigner`, `Signer` | Supply `RuntimeAdapter.identity` for public key and relay queries or register an identity service. Implement `RelaySigner` for signing and encryption. Both paths receive the trusted window ID. |
| `CryptoAdapter`, `HashVerifierAdapter` | Verify document bytes in `kehto-nip` and incoming events in the relay transport. For deterministic IDs use `RelayOptions.random_id`, `PermissionAdapter.random_id` and `IncRuntime::with_id_source`. |
| `HotkeyAdapter.executeHotkeyFromForward` | Set `RuntimeAdapter.hotkeys` for the six keyboard fields and source window. Use the keys service for action bindings. |
| `RelayConfigAdapter`, `RelayPoolAdapter` | The host owns relay lists and suggestions. Select destinations with `select_relay_tier`. Pass the approved URLs to `subscribe_to_relays` and `publish_to_relays`. Dropping `RelaySubscriptionHandle` unsubscribes. |
| `cache`, `relay-pool` | Supply `RelayOptions.cache` for the direct pool. Compose both providers with `kehto_services::create_coordinated_relay` for service-backed reads. |
| `ConfigAdapter.getNappUpdateBehavior`, `PendingUpdate.resolve` | Attach a host callback with `PendingUpdate::new(&entry, new_hash).with_resolver(callback)`. Register the proposal with `runtime.set_pending_update(&token, proposal)`, then call `resolve` with `PendingUpdateAction::Accept` or `Block`. |
| `WindowManagerAdapter`, `DmAdapter` | Create windows in your UI layer and use `kehto-wm` for window state. Register a `dm` service for messaging. |
| `EnforceConfig`, `NapEnforceConfig`, `onAclCheck` | Use `create_enforce_gate_with` or `create_nap_enforce_gate_with` for custom lookup, policy and audit callbacks. The standalone hook can inspect an optional message. `RuntimeAdapter.on_acl_check` receives the verified identity and `EnforceResult` without the payload. |
| `ConsentRequest.resolve`, `ApprovalSignal` | A legacy consent handler can return the choice or give the UI a `ConsentRequest`. For scoped approvals use `ApprovalAnswer` and check `signal.aborted()` before deferred effects. |
| `onFirewallEvent`, `getFocusContext`, `onPendingUpdate` | Supply the corresponding snake-case callbacks on `RuntimeAdapter`. Clock, storage-error and rate-limit callbacks live on `PermissionAdapter`. |

The shell checks required interfaces and reports launch errors. A failed
artifact check stops launch before registration. Store a stable host slot
with `with_instance_id` if it needs to survive a reload. Legacy AUTH arrays
and shell secrets have no role in NIP-5D registration. When migrating
older permission stores, `DEFAULT_RULE_GRANT_PREFIX` identifies historical
rule grants. New policies use `PermissionAdapter.default_decision`.

An update decision runs the attached callback once. The host checks the
original session token, clears the proposal and decides whether to block
the candidate or verify and launch the new build. Clearing the proposal
or retiring the original document disables stale dialog callbacks.

Run `cargo doc -p kehto-runtime --no-deps --open` for signatures and
`cargo test -p kehto-runtime` for the contract tests. The direction table in
`tests/fixtures/nap-directions.tsv` records each NAP revision. The denial
suite replays 121 cases from `kehto/web` at `cce65053`. It checks four
intentional differences for NAP-RESOURCE draft #80 at `ae5b9c6`. Failures
use a machine code and diagnostic message, and cancellation sends no reply.
NAP-STORAGE draft #3 at `4f4cf0c` requires manifest isolation. To recognize
successful writes, check for absence of `error`. The additional `ok` field
preserves the web output.

The ten steps in `tests/fixtures/config.jsonl` compare the web host's
settings reads, relay writes, publish results and local history with Rust.
Rust enforces a smaller ring limit on the next insertion even when the
previous history was larger than the new limit.

## License

MIT
