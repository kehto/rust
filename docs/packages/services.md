# Reference services

The factories in `kehto-services` connect applet requests to host-owned data, devices and transports. Pick the handlers you need. You can register each wire handler through the same runtime interface as a custom handler.

| Package | `kehto-services` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/services`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/services) |
| Reference | [Rust API](/api/kehto_services/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/services) |

## Choose a handler

| Need | Factories or helpers | What the host supplies |
| --- | --- | --- |
| Theme and preferences | `create_theme_service`, `create_config_service`, `create_keys_service` | Current palette, settings UI for the applet's schema, persisted choices and input policy |
| Account | `create_identity_service` | Current public identity and profile lookups |
| Notifications | `create_notify_service`, `create_notification_service` | Permission requests, user-facing actions and local history |
| Link and intent routing | `create_link_service`, `create_intent_service`, `create_catalog_intent_resolver` | Approved destinations, verified handlers and selection |
| Relays and counts | `create_relay_pool_service`, `create_coordinated_relay`, `create_count_service` | Relay selection, subscriptions, network I/O and local cache |
| Outbox | `create_outbox_service`, `create_relay_pool_outbox_router` | Discovery, host signing, publication and observed destinations |
| Social data | `create_common_service`, `create_lists_service`, `create_dm_service` | Account selection, NIP-51 data, private delivery transport and key operations |
| Files and resources | `create_fs_service`, `create_resource_service`, `create_upload_service` | Confined files, verified resource resolver, uploader and budgets |
| Devices | `create_gamepad_service`, `create_serial_service`, `create_ble_service`, `create_webrtc_service` | Focus, user selection, device access and peer transport |
| Playback | `create_media_service` | Playback backend, audio focus and resource policy |
| ContextVM | `create_cvm_service` | Verified selection, transport, limits and consent |

Some helpers live entirely in the host. For example, `create_notification_service` builds a local registry. Pass `registry.notify_options()` to `create_notify_service` to handle applet messages. The `create_cache_service` helper and [model providers](../llm.md) add no browser domains. See the [Rust API](/api/kehto_services/index.html) for provider traits and options.

Choose the private-message transport explicitly. Cordn requires an authenticated codec or an already authorized client. NDR rejects a second recipient before opening a session. The NIP-17 adapter can wrap a private message separately for each recipient and keep the sender's copy.

For [intent handoff](../how-tos/intent-handoff.md), the host looks up the sender from the authenticated registration. The target callback retains the work before the caller receives a successful result.

## Attach and operate

Register by bare name. Keep a clone of a shared handle when the host needs to publish updates. Capture the caller from the service context. Propagate a cancellation signal into provider work and release external resources on revocation. Route late results through the exact service endpoint.

For relay work, the host approves the resolved plan before execution. Use `relay` for the normal registration. `relay-pool` is also a supported service slot. If both are registered, the runtime chooses `relay`. An explicit subscription relay takes precedence over discovery and cache selection.

Test in three steps. First drive the handler with a controlled provider. Then register it on a restrictive runtime and check denial and cancellation. Finally exercise the real binding in the intended webview. Start with [a live theme change](../how-tos/add-reference-service.md), [gamepads](../gamepad.md), [media](../media.md) or [provider migration](../migrations/SERVICES-MIGRATION.md).

## Set ContextVM limits

Pass a `CvmTransport` to `CvmServiceOptions::new(transport)`. Check the
`Result` from `create_cvm_service(options)` before registering it under
`cvm`. The service validates settings and registry entries at construction.
The registry starts empty. Add only tool families the host permits.

| Setting | Default | Scope |
| --- | ---: | --- |
| `concurrency.max_in_flight` | 8 | Running operations per authenticated endpoint. At least one slot is required. |
| `concurrency.max_queued` | 32 | Waiting operations per endpoint, in arrival order. Set to zero to refuse work when all active slots are taken. |
| `max_timeout_ms` | 300,000 | Upper bound on requested durations. A longer valid request returns `timeout out of policy`. |
| `server_request_timeout_ms` | 30,000 | How long an applet can take to answer a server request. |

Under [NAP-CVM draft #31](https://github.com/napplet/naps/blob/28cf1bdb5c6412bfbfcecb79a5a5121e18376f2f/naps/NAP-CVM.md),
`timeoutMs` defaults to 30,000 and accepts integers from 1 through 300,000.
The deadline includes time in the queue, approval and transport.
Call [`runtime.poll()`](./runtime.md) on a timer as well as on provider wakeups.
An expired queued request returns `relay timeout` without a network call.
An already published operation may still finish remotely.

Use `create_nostr_cvm_transport` or implement `CvmTransport`. Authenticate
the server by its public key. Keep signing and payment decisions in the host.
Use `request` for Model Context Protocol requests. Use `publish` for
notifications and responses, which complete on publication. Pass the
transport's mapped request handle to `cancel`. The `cvm.close` operation
can release a session even when the queue is full.

## Report approval failures

When a provider needs [scoped approval](../firewall-approvals.md),
`approval_failure(status, denied)` maps each `ApprovalFailure` to a
message. Pass the domain's own denial text as `denied`.

| Status | Helper result | Host interpretation |
| --- | --- | --- |
| `Denied` or `Cancelled` | `denied` | Policy refused the request or the operation stopped. Handle a domain-specific cancellation code first. |
| `Capacity` | `approval capacity reached` | The host cannot store another grant. |
| `Busy` | `approval busy` | A queue, rate limit or busy policy manager prevented approval. |
| `Unavailable` | `approval unavailable` | The host could not obtain a decision or persist it. |

These are Kehto helper results. Use the domain's own wire error fields.
Keep the original cause in host diagnostics. For example, a full ContextVM
work queue returns `policy denied` even though no user declined a prompt.
Run `cargo test --locked -p kehto-services --test cvm_protocol` to exercise
queue isolation, timeouts and cancellation.
