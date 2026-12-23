# Compatibility register

Use this page to find a diagnostic, update a caller and check when an old path can go away. The entries cover behavior shared with the [pinned Web revision](./parity.md). Rust starts at 0.1.0. No earlier release of these Rust crates needs a data conversion by default.

Send diagnostics to a host log. Keep the stable identifier and migration advice. Leave out request bodies, addresses, identities, paths and secrets. A quiet log alone cannot prove that other hosts and applets have migrated.

## Stored grants and policy

### `KEHTO_ACL_PUBLISHER_KEYS`

**Owner** · `kehto-acl`. Import `pubkey:dTag:hash` keys only from a store known to use that format. Save the resulting `dTag:hash` records and their format version together. An identifier can contain a colon. Automatic detection could assign a grant to the wrong principal.

`src/migration.rs` reports once per import that converts any keys through `migrate_acl_state_with_report`. The pure `migrate_acl_state` wrapper has no logger. `tests/state.rs` checks collisions, policy preservation, a quiet second import and redaction. Keep the importer while supported hosts have publisher-prefixed snapshots. See [ACL migration](./migrations/ACL-MIGRATION.md).

### `KEHTO_ACL_WEB_RECOVERY`

**Owner** · `kehto-acl`. The Web recovery reader `deserialize` can skip malformed entries or return an empty permissive policy. Keep it for inspecting damaged Web exports. Use `try_deserialize` for an authority store. On error, preserve the last valid policy or deny access.

`src/persistence.rs` provides `deserialize_with_report` for a host import. It reports once for a damaged input. The original pure reader cannot emit a host diagnostic. `tests/persistence.rs` exercises recovery and strict rejection. The runtime reads strictly in `crates/runtime/src/access.rs` and reports a load failure as `KEHTO_ACL_LOAD` in `runtime.rs`. Remove loose recovery once supported stores have migrated to validated snapshots.

### Historical bit names

**Owner** · `kehto-acl`. `CAP_SIGN_EVENT`, `CAP_SIGN_NIP04` and `CAP_SIGN_NIP44` identify historical mask bits 5, 6 and 7. Current policy assigns those positions to `identity:read`, `keys:bind` and `keys:forward`. Use `cap_to_bit` with the current capability name. No applet signing endpoint is implied.

`src/capabilities.rs` marks all three names deprecated. Rust can identify an old name at compile time. A runtime can see only the numeric mask. `tests/parity.rs` checks the bit assignments. Retire the names once import tools have switched to named capabilities and the old masks have been reviewed.

### Behavioral firewall

**Owners** · `kehto-runtime` and `kehto-rate-limit`. The legacy module reads previous behavioral policy and startup budgets. Use [scoped permissions](./firewall-approvals.md) with an independent rate limiter for new integrations.

| Diagnostic | Trigger and replacement |
| --- | --- |
| `FW-RUNTIME-LEGACY-GATE-001` | First evaluation of the old temporal gate. Configure `RuntimeAdapter.permissions` and move rate limits to `PermissionAdapter.rate_limiter`. |
| `FW-RUNTIME-LEGACY-IGNORED-001` | A legacy adapter or observer was supplied alongside scoped permissions. Only scoped permissions apply. Move storage and audit callbacks to the permission adapter. |

`crates/runtime/src/legacy.rs` reports each condition once per runtime. `crates/rate-limit/src/legacy/` stays pure. Both crates have `tests/legacy.rs`. The shell forwards consent through `crates/shell/src/bridge/consent.rs`. Its `tests/bridge/consent.rs` covers both runtime placements and the warning. The old gate remains through the next minor release at minimum. Migrate stored settings, budgets and observers before scheduling removal.

The conformance target installs an isolated adapter in `TargetSession::open_legacy_firewall` in `crates/conformance/src/kehto/policy.rs`. It exercises `FW-RUNTIME-LEGACY-GATE-001` once per variant that tests the old gate. `crates/conformance/tests/hooks.rs` checks that the denial stays within that session, including for endpoints with the same manifest. Retire this probe with the runtime adapter.

## Relay integration

**Owner** · `kehto-runtime`. Older host adapters can send a different carrier or lack a planner. The relay handler reports each identifier once per handler. Paths below are relative to `crates/runtime/`. Follow [NAP-RELAY and NAP-RESOURCE](./reference/protocols.md) for wire fields.

| Diagnostic | Old path and migration | Source and regression |
| --- | --- | --- |
| `FW-RELAY-NETWORK-LEGACY-001` | A host chooses unhinted destinations without scoped approval. Configure `RuntimeAdapter.permissions` and approve the resolved set. | `src/relay/plan.rs` · `tests/relay_plans.rs` |
| `FW-RELAY-SERVICE-LEGACY-001` | The runtime refuses a handler missing a required planner or executor. Implement both operations on `RelayPlanningServiceHandler` and expose it through `ServiceHandler::relay_planner`. Only local work with no destinations can use `execute_local_relay_operation`. | `src/service.rs` · `src/relay/{handler,plan,read,publish}.rs` · `tests/{relay_plans,providers}.rs` |
| `KEHTO_COMPAT_RELAY_QUERY_HINT` | An approved `relay.query.relay` is a Kehto extension. Subscribe with `options.relay` and collect through EOSE. | `src/relay/plan.rs` · `tests/relay_plans.rs` |
| `KEHTO_COMPAT_RELAY_EVENT_CARRIER` | A host puts `event`, `relay` or `resources` at the top level. Return `result.event` with `result.sidecar`. The live intake can report the old shape. Pure conversion has no sink. | `src/relay/read.rs` · `tests/relay_delivery.rs` |
| `KEHTO_COMPAT_RELAY_PUBLISH_RESULT` | A service returns `accepted`, `message` or `relay.publish.error`. Return `relay.publish.result` with `ok` and any `error`. | `src/relay/publish.rs` · `tests/relay_publish.rs` |

Retire host-only routing after all relay providers supply immutable, approved destinations. Keep refusing unplanned work. Remove the query extension after callers adopt subscriptions. Remove the two result conversions after relay service implementations use current envelopes. The supported registration slots `relay` and `relay-pool` can coexist. The runtime prefers `relay`.

## Reserved FLOW service name

### `KEHTO_FLOW_RESERVED`

**Owner** · `kehto-runtime`. The [draft FLOW domain](./how-tos/flow.md)
reserves `flow` for `FlowService`. Previously a host could use that name
for a private extension. Rename the extension and update its grants, or
register the session-bound service and use `Runtime::flow_command`.
The runtime rejects a generic provider, keeps any current FLOW service
intact and warns once per runtime. The ordinary JSON dispatcher cannot
carry a FLOW operation. Existing INC bindings keep their JSON rules.

`crates/runtime/tests/flow_policy.rs` checks the warning and provider
retention. The shell's browser and worker tests exercise the supported path.
Keep the diagnostic until hosts using the old name have migrated. Review
the reservation if the draft changes domain. Binary Web support depends on
[draft 166](https://github.com/napplet/naps/pull/166) and pending NIP-5D
wire wording. Review both before making a conformance claim.

## Session and storage boundaries

**Owner** · `kehto-runtime`.

- **`KEHTO_INC_DTAG_TARGET_RETIRED`**. `inc.channel.open` rejects a manifest identifier as a destination. Use the opaque endpoint from an `inc.event` sender or `Runtime::get_inc_endpoint_id`. `src/inc/mod.rs` reports a rejected manifest target once per runtime. `tests/inc.rs` and `tests/inc_parity.rs` cover targeting and lifecycle. Keep the rejection. Retire the diagnostic after pre-endpoint clients have migrated.
- **`KEHTO_STORAGE_WRITE_OK`**. Successful set and remove replies include the additive Web field `ok: true`. Inspect `error` to detect a failed write. A producer in `src/storage.rs` cannot observe which response property an applet reads. Warn at a consumer boundary if an applet SDK can detect that dependency. `tests/storage.rs` covers successful and failed operations. Remove the extra field after Web consumers and the SDK stop depending on it.
- **Session registry**. The Web alias `createNappKeyRegistry` has no Rust entry point. Use `create_session_registry`. `tests/sessions.rs` covers the mapping. Pass a verified `SessionEntry` when clearing persisted data. A caller-supplied name alone cannot authorize cleanup.

## Publication readers

**Owner** · `kehto-nip`. Older multi-file publications still need to be inspected and republished. Follow the [event schema migration](./migrations/NIP-5D-EVENT-SCHEMA.md) before launching an applet.

| Diagnostic | Trigger and replacement | Source |
| --- | --- | --- |
| `KEHTO_COMPAT_LEGACY_MANIFEST` | First successful resolution of a verified aggregate in a process. Republish a single HTML artifact with the current NIP-5D schema. The web projection rejects legacy aggregates. | `src/nip5d/legacy.rs` and `src/nip5d/resolver.rs` |
| `KEHTO_COMPAT_AGGREGATE_HASH` | First call to the deprecated `aggregate_hash()` getter in a process. Call `artifact_hash()`. Reading an output field such as `manifest.aggregate_hash` has no runtime hook. | `src/nip5d/resolver.rs` |

`tests/resolver.rs` checks warning frequency and failed resolutions. `tests/aggregate.rs` checks the aggregate format. Retire the reader after supported publishers have republished and old caches have migrated. Retire the getter after host callers adopt the artifact name.

## Reference services

**Owner** · `kehto-services`. Each host-only authorization path lets a host keep its existing policy while migrating to verified principals and scoped approvals. `src/approval.rs` routes a diagnostic once per service instance on actual use. `tests/host/approval.rs` covers the shared path. The [service register](https://github.com/kehto/rust/blob/main/crates/services/COMPATIBILITY.md) gives the specific warning sites, tests and removal prerequisites.

| Identifier | Required migration before removal |
| --- | --- |
| `FW-COMMON-LEGACY-001` | Supply `plan_relays` for social operations. |
| `FW-COUNT-LEGACY-001` | Bind counts to the approved relay and filters. |
| `FW-DM-LEGACY-001` | Give the DM adapter an immutable relay plan. |
| `FW-FS-LEGACY-001` | Check scoped paths as well as backend confinement. |
| `FW-LINK-LEGACY-001` | Approve the interface and exact target URL. |
| `FW-LISTS-LEGACY-001` | Plan the list mutation and relay destinations. |
| `FW-NOTIFY-LEGACY-001` | Approve presentation and badge effects. |
| `FW-OUTBOX-LEGACY-001` | Include discovery and explicit destinations in the approved plan. |
| `FW-RESOURCE-LEGACY-001` | Approve resources and verify the actual destination at every hop. |
| `FW-UPLOAD-LEGACY-001` | Approve the upload plan before using its transport. |
| `FW-UPLOAD-NIP96-HEX-001` | Keep the default Base64 payload tag. Explicit hex encoding for older servers warns once per uploader in `src/files/http_uploader.rs`. `tests/files_http.rs` covers both. Retire after servers and Web callers migrate. |

The old notification registry remains a host utility. The wire rejects `notify.create`, `notify.list` and `notify.read`. Use `notify.send` and `notify.dismiss`. `tests/host/notify.rs` covers rejection. `HostCacheBridge` and `CacheServiceOptions` are supported names for one trait. A re-export has no separate runtime behavior. See [service migration](./migrations/SERVICES-MIGRATION.md).

## Browser bindings

**Owner** · `kehto-shell`. The [embedded binding](https://github.com/kehto/rust/tree/main/crates/shell/src/projection/vendor) keeps older applets usable during migration. The diagnostics run in `src/projection/vendor/prelude.html`. `src/projection/binding.test.mjs` checks warning content, frequency and redaction. Browser tests below live in `tests/browser/specs/`.

| Identifier | Old call and replacement | Limit and browser test |
| --- | --- | --- |
| `KEHTO_CVM_FAMILY_SELECTOR` | Replace a string selector with `{ family }` or `{ schemaHash }` in registry calls. | Once per frame · `services.spec.mjs` |
| `KEHTO_COMPAT_INTENT_INC` | A matching INC listener can consume a delivery when no canonical listener exists. Register `intent.onDelivery`. Set `NappletCompatOptions.intent_over_inc` to false for strict buffering. | Once per frame · `namespace.spec.mjs` |
| `KEHTO_COMPAT_INTENT_OBJECT_INVOKE` | Replace object-form `intent.invoke` and `intent.open` calls with `(uri, options)`. | Once per applet · `intent.spec.mjs` |
| `KEHTO-MEDIA-COMMAND-CALLBACK` | Replace positional callback arguments with a single command object in `media.onCommand`. | Once per endpoint · `events.spec.mjs` |
| `KEHTO-MEDIA-SEND-COMMAND` | Replace `media.sendCommand` with `media.command(sessionId, { action, value, reason })`. | Once per endpoint · `events.spec.mjs` |

Migrate consumers for each row and coordinate the corresponding Web binding change before removing a path. Regenerate the prelude, verify the upstream digest and add negative tests for the retired signature. The INC listener bridge is local to the frame. Intent deliveries retain their own wire type.

### Imported approval records

**`DEFAULT_RULE_GRANTS`** · The optional `kehto-shell` approval panel can display and revoke old Web grants whose IDs start with `rule:`. New hosts should connect `ui.default_decision()` to `PermissionAdapter.default_decision` so policy is evaluated live. The browser adapter in `src/approval/` warns once per mounted panel that encounters an imported record. `tests/browser/specs/approval.spec.mjs` exercises both paths. Retire this support after older Web stores have been migrated and their generated records cleared.

## Removal process

For each retained path, identify supported consumers, verify their migration, announce a removal release and update the code, tests, guide and this register together. Record the removal PR and release here. Any removal affecting the public API during 0.x needs a minor version. The [protocol revisions](./reference/protocols.md) identify draft dependencies.
