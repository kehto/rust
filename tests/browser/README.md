# Kehto browser tests

Run a signed napplet in Chromium, Firefox or WebKit and inspect its messages on both sides of the iframe. The same suite drives [Field desk](../../examples/host-shell/README.md), the standalone Rust shell.

## Run locally

Start at the workspace root with Rust 1.95 or later and Node.js 22 or later. Playwright builds the test host and the example from the workspace lockfile.

```sh
cd tests/browser
npm ci
npx playwright install --with-deps chromium
npm run coverage
```

For a quick rerun, use `npm test -- specs/transport.spec.mjs`. For all three browsers, install the other engines and run the complete suite.

```sh
npx playwright install --with-deps firefox webkit
npm run test:all
```

Playwright saves a trace for each failure. Open one with `npx playwright show-trace` followed by the path from the failure report. Use a separate, disposable directory in `KEHTO_BROWSER_RESULTS` when running two suites at once. Playwright clears the output directory at startup.

Run `npm run test:docs` from this directory after [building the manual](../../docs/guides/docs-site-runbook.md).
This separate suite starts a local Pages preview. It searches both API spellings, opens a Rust method from its comparison and checks the phone layout and missing-index message.

## What the tests cover

| Path | Checks |
| --- | --- |
| [Loading](specs/loading.spec.mjs) | Exact signed bytes, early namespace injection, sandbox, parent and child CSP, denied navigation and nested contexts |
| [Transport](specs/transport.spec.mjs) | One child-created private channel per document, source checks, redacted diagnostics, malformed handoffs, delayed admission and teardown |
| [Bindings](specs/bindings.spec.mjs) | Optional shell readiness, grants, private ports and storage isolation |
| [Namespace](specs/namespace.spec.mjs) | All projected domains, nested method names and argument counts against the [web vectors](../../crates/shell/tests/projection-vectors.json) |
| [Events](specs/events.spec.mjs) | Host changes, media sessions, subscriptions, published events and out-of-order replies |
| [Devices](specs/devices.spec.mjs) | Focused controller snapshots, local keyboard actions, mock serial, BLE and WebRTC sessions |
| [Services](specs/services.spec.mjs) | Direct messages, lists and ContextVM requests against the shared mock store |
| [Resources](specs/resources.spec.mjs) | Byte decoding, cancellation and writes to the mock filesystem |
| [Intent](specs/intent.spec.mjs) and [INC](specs/domains.spec.mjs) | URI normalization, independent subscriptions, retained channel events and upload correlation |
| [Approval prompts](specs/approval.spec.mjs) | Signed launches, optional grants, stale answers, revocation and storage recovery |
| [Approval rules](specs/approval-rules.spec.mjs) | Scoped changes, invalid input, storage failures and restoring the host’s defaults |
| [Field desk](specs/example.spec.mjs) | Startup, checklist changes, live theme, storage grants, reload, remount and shutdown |

The [driver](lib/host.mjs) signs the exact HTML bytes with a temporary publisher key. The [Rust host](fixture/src/main.rs) verifies them, prepares the document and keeps each frame identity in Rust. Playwright intercepts requests to `https://kehto.test` and only lets the parent forward messages to that host over standard input. The example uses its own loopback server.

The host uses the real runtime, [mock services](../../crates/mocks/README.md) and an in-memory upload adapter. A test can control parent replies to check lost, delayed or malformed responses. Invalid bootstrap tests use isolated frames without Rust registrations. A few tests synthesize browser events to cover cases such as reuse of the exact same JavaScript port object. The suite needs no physical controllers, relays or native webview toolkit.

The approval module runs only in the trusted parent document. The message route accepts only admission, message and close callbacks. Approval tests use a separate management callback that checks the calling frame and parent URL. The Node driver submits signed bytes and prompt answers directly to Rust.

## Read the coverage report

`npm run coverage` collects Chromium V8 counters from the scripts that actually ran. It writes `test-results/projection-coverage.json`. The gate requires every executable line in the parent module, private channel, approval UI and both example scripts. It also checks each local edit recorded by the [prelude generator](../../crates/shell/src/projection/sync-prelude.mjs) and [approval UI generator](../../crates/shell/src/approval/sync-ui.mjs). For an edit inside a multiline expression, the counter belongs to its innermost enclosing statement.

Approval UI edits use the line numbers in the combined `WEB_APPROVAL_JS` module. The other approval counters use the line numbers in each source file.

The same 100% gate applies to the unchanged upstream prelude. The report lists it separately so you can distinguish an upstream gap from a local edit. One fault test passes an unsupported domain directly to the pristine prelude template without a Rust registration. It verifies the empty fallback and the closed port. The production path rejects that required domain before rendering.

These numbers measure executable lines. Branch coverage and platform-specific native integrations are outside this suite.

See the [protocol revisions](../../docs/reference/protocols.md) for the exact Kehto web commit and NAP contracts. The transport follows [NIP-5D draft 2303 at c56ab13d](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md). The first valid handoff binds the verified document. Optional `shell.ready` only requests its environment.
