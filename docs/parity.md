# Web and Rust parity

Start with the behavior your host uses. The comparison suite runs the same inputs through [kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d) and Rust. The API report helps you find the corresponding Rust functions and compare their signatures. A matching name alone gives no evidence about behavior.

## Replay the recorded behavior

Run these commands from the Rust checkout. Once Cargo has cached the dependencies, you can add `--offline`. The Rust tests read committed fixtures and need no web checkout.

```sh
cargo test --locked -p kehto-parity
cargo test --locked --workspace --all-features
```

The first command follows signed applets across crate boundaries. The runtime tests verify the publications and assign domain grants explicitly. The shell tests cover how a host derives those grants.

The host trace sends 46 messages through an actual runtime with identity, configuration, theme and notification services. It checks which window receives each reply, the order and contents of those replies, and when the host stays silent. The trace revokes and restores storage access, unregisters a window and reopens it. Rust also checks that the original transport token cannot address the replacement.

A second trace uses the same signed publications with mock services. One window changes a follow list, mutes a public key and reacts to a note. Another window reads the updated identity and event count. Both subscribe to direct messages. Restoring a revoked grant leaves the old subscription closed, and reusing a window name never restores its previous subscription.

The same package also runs Rust integration tests for relay services on a dedicated worker. They cover cached events, pending queries and delivery after a window name changes hands.

The workspace run includes each crate's own tests. The table lists examples you can reproduce from the web captures.

| Package | Evidence |
| --- | --- |
| `acl` | Capability bits, sender and recipient checks, state transitions and persisted policy under both defaults |
| `firewall` | Permission scopes, principal isolation and grant decisions |
| `rate-limit` | Operation and prompt budgets, including the legacy API |
| `nip` | Signed named, root and snapshot manifests, invalid artifacts, list and relay metadata |
| `runtime` | Request direction, denial envelopes, live configuration changes, event replay, relay filters, approvals and inter-applet channels |
| `services` | Host callbacks, relay planning, device requests, file access, uploads, model provider streams and direct-message adapters |
| `mocks` | Seeded accounts and clocks, ordered live deliveries, social mutations, teardown and final state |
| `shell` | Verified HTML, content security policy, origin rules, prelude source and worker placement |
| `wm` | Window creation, focus, workspace changes, hooks and destruction |
| `conformance` and `cli` | Probe fixtures, report formats, command arguments and defaults |

## Compare against a fresh web build

Use Git, Node.js 22.23.5 or a newer 22.x release, and pnpm 10.8.0. CI uses a separate checkout so stale build output cannot count as a fresh capture.

```sh
web="$(mktemp -d)/web"
git clone --filter=blob:none --no-checkout https://github.com/kehto/web.git "$web"
git -C "$web" checkout --detach cce65053597a0145130761c2a3689e3a4649d55d
pnpm --dir "$web" install --frozen-lockfile
pnpm --dir "$web" build
node scripts/parity.mjs check "$web"
node crates/shell/src/projection/check-maintainers.mjs "$web"
cargo test --locked --workspace --all-features
```

`check` verifies the web commit and checks for edits to package sources. It reads the public TypeScript declarations, runs the web scenarios and compares the results with the committed fixtures. It also runs the package capture scripts listed in `scripts/parity.mjs`. Some scenarios deliberately trigger legacy or invalid-message warnings. A successful comparison exits with status zero and leaves the fixtures unchanged.

`check` also rebuilds the optional browser approval module and compares its source, styles and native integration changes with the packaged files. `check-maintainers.mjs` rebuilds the prelude and signs fresh test documents in a temporary directory. It verifies those signatures and compares the resulting documents with the recorded ones.

To include the draft FLOW assets in the parity CI job, build [both references](./guides/index.md#compare-with-web) and run `scripts/ci-parity.sh "$web" "$sdk"`. It generates rustdoc, tests the capture scripts, checks the packaged browser assets and runs the Rust integration suite. The job requires 100% line, branch and function coverage for `scripts/parity.mjs` and the central JavaScript helpers in `tests/parity/web`.

## Find a matching Rust API

Search the [Web to Rust lookup](./reference/lookup.md) by either spelling. The manual and CI report use the same index. To generate the files locally, run

```sh
cargo doc --locked --workspace --no-deps --all-features
node scripts/parity.mjs audit
```

Open `target/parity-report.md` or download it from the `quality-and-parity` artifact in CI. The report lists 23 typed import paths across 11 packages. It includes 396 function signatures and 1,024 callable members, counting re-exports at each import path. The four untyped paths cover browser assets and package metadata.

Each fraction shows how many web declarations have a candidate in rustdoc. The detail tables display the Rust path and signature beside each web declaration. For example, look up `createState` under `@kehto/acl` to see the explicit `DefaultPolicy` parameter in `kehto_acl::create_state`. A separate column counts operations available only through the browser module bundled with `kehto-shell`.

The report groups unmatched functions under **Functions without a direct match**. Check this table for alternate entry points and features absent from Rust. The member comparison follows public callback fields through optional and boxed types. It recognizes `ServiceHandler` and `IntentResolver` implementations. Other traits and callbacks on a different adapter may appear unmatched.

| Web | Rust |
| --- | --- |
| `createNappKeyRegistry`, an alias of `createSessionRegistry` | Use `kehto_runtime::create_session_registry`. |
| `isRelayPlanningServiceHandler` | Use `is_relay_planning_service_handler` to check whether the provider exposes both planning and execution through `ServiceHandler::relay_planner`. |
| `MockDmService.receive` | Domain-specific mock controls share the `MockService` receiver. Call `receive_dm` on a direct-message mock. |
| `ConfigService.publishValues` | Retain the service's `ConfigHandle` with `service.handle()` before registering the service. Call `handle.publish_values` on the retained handle. |
| `isMockWorkerData` | Pass raw JSON bytes to `kehto_mocks::is_mock_worker_data`. The decoded `MockWorkerData` type already rules out functions and cycles. |
| `createBrowserApprovalUi` | Use `kehto_shell::create_browser_approval_ui` to connect your permission manager. The optional `WEB_APPROVAL_JS` module exports `connectBrowserApprovalUi` for the trusted parent document. |
| `dedicatedWorkerScope` | Start a worker with `kehto_shell::start_runtime_worker` or `kehto_shell::start_service_worker`. These use channels on native threads. |
| `isDirectCli` | Node checks the entry script's filename. Rust separates the executable from the library so importing it never runs the command. |
| `runKehtoCli` | Use `kehto_cli::run_kehto_cli` or run the `kehto` executable. The conformance argument parser belongs to `kehto-conformance`. |

## Differences to account for

The [protocol revisions](./reference/protocols.md) govern wire behavior. Some tests record a difference deliberately.

- **Storage isolation.** The web revision lets a root publication and a snapshot with identical bytes and empty identifiers read the same value. Rust includes the verified manifest key in the storage scope. The regression test records the web read and requires the Rust read to return `null`.
- **Instance lookup.** A verified NIP-5D session has an empty public key. The web registry's `getInstanceId` cannot find that session by key. Rust's `get_instance_id` reads the instance ID from the window entry, matching `getEntryByWindowId` in web.
- **Key bindings.** When two actions request one chord, Rust follows NAP-KEYS at `f3292a1` and leaves the second action unbound. The pinned web implementation allows both bindings. The shortcut trace checks that the second window can claim the chord once the first window closes.
- **Publication metadata.** Rust accepts NIP-34 source coordinates for kind `30617`. The pinned web resolver also accepts other kinds.
- **Mock identifiers.** The Rust COMMON mock rejects fields too long for a one-byte NIP-19 length. The web mock can truncate that length.
- **Navigation history.** NAP-NAVIGATION at `9a4b179` makes payload presence significant and requires a finite timeout. The web mock treats an absent payload like `{}` and requires a manual timeout. The Rust mock distinguishes the two and expires pending revisits after 30 seconds on the mock clock. Set `revisitTimeoutMs` to change the delay or call `timeout_revisit` to end the wait early.
- **Host responsibilities.** Frame and referrer checks that require a DOM run in `WEB_PROJECTION_JS`. Rust keeps the realm protections enabled. CI exercises Chromium, Firefox and WebKit and measures JavaScript coverage with V8 in Chromium. Each host still needs to test its own webview, native message boundary and providers.
- **Protocol scope.** The tracked NAP revisions have no CLASS, CONNECT or LLM contracts. Rust omits their wire mocks, the CONNECT grant helpers and the LLM service and validators. A host can use the in-memory loopback transport or model provider helpers independently. The suite compares provider behavior separately from protocol conformance. Paja remains in the web project.

Rust line coverage measures which source lines the tests exercise. It cannot establish that every provider, platform or input behaves identically.

### Draft FLOW projection

The pinned Kehto Web comparison predates [NAP-FLOW](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md).
The [separate guest source](https://github.com/napplet/web/tree/a112d0db9d28f3e999ee0ea6fb38676b8fa67daf/packages/core/src/flow)
provides the binding and Web value inspector. The parity job rebuilds
those checked-in assets and verifies their hashes. The Web declaration
counts above cover the original comparison only.

`FlowService` runs in the owning runtime. It exposes no generic JSON
route, default mock or standalone CLI provider. A host needs an authenticated
projection supporting the full [Web value and transfer proposal](https://github.com/napplet/naps/blob/e52e4538d4b4f20ab644c51eadb8063fc2ff4adb/projections/web.md).
The current NIP-5D wire wording still specifies JSON. The CLI's existing
profiles cannot demonstrate binary conformance.

The [FLOW example](./how-tos/flow.md) uses the real runtime in Wasm.
The shell and runtime tests cover exact grants, worker placement and
cleanup. The browser tests exercise the pinned binding on signed documents
with networking disabled, including transfer, cancellation and chaining.

## Update a comparison

When changing the web pin, review the affected contracts first. Update the checkout revision in CI and the capture scripts together. Run `node scripts/parity.mjs record "$web"` to refresh only `tests/parity/fixtures/api.json` and `behavior.json`. Each package script documents how to refresh its own fixtures.

Inspect the diff and add a Rust regression for each change. CI requires a migration note for every unmatched Web function and callable member. Restore the missing API or document the difference in `tests/parity/web/differences.mjs` for functions or `tests/parity/web/member-notes.mjs` for members. Rerun the parity job and the workspace tests.
