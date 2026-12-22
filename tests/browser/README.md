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

## What the tests cover

| Path | Checks |
| --- | --- |
| [Loading](specs/loading.spec.mjs) | Exact signed bytes, early namespace injection, sandbox, parent and child CSP, denied navigation and nested contexts |
| [Transport](specs/transport.spec.mjs) | One child-created private channel per document, source checks, malformed handoffs, delayed admission and teardown |
| [Bindings](specs/bindings.spec.mjs) | Optional shell readiness, grants, private ports and storage isolation |
| [Namespace](specs/namespace.spec.mjs) | All projected domains, nested method names and argument counts against the [web vectors](../../crates/shell/tests/projection-vectors.json) |
| [Field desk](specs/example.spec.mjs) | Startup, checklist changes, live theme, storage grants, reload, remount and shutdown |

The [driver](lib/host.mjs) signs the exact HTML bytes with a temporary publisher key. The [Rust host](fixture/src/main.rs) verifies them, prepares the document and keeps each frame identity in Rust. Playwright intercepts requests to `https://kehto.test` and only lets the parent forward messages to that host over standard input. The example uses its own loopback server.

The host uses the real runtime, [mock services](../../crates/mocks/README.md) and an in-memory upload adapter. A test can control parent replies to check lost, delayed or malformed responses. Invalid bootstrap tests use isolated frames without Rust registrations. A few tests synthesize browser events to cover cases such as reuse of the exact same JavaScript port object. The suite needs no physical controllers, relays or native webview toolkit.

## Read the coverage report

`npm run coverage` collects Chromium V8 counters from the scripts that actually ran. It writes `test-results/projection-coverage.json`. The gate requires every executable line in the parent module, private channel and both example scripts. It also checks each local edit recorded by the [prelude generator](../../crates/shell/src/projection/sync-prelude.mjs). For an edit inside a multiline expression, the counter belongs to its innermost enclosing statement.

The report lists unchanged upstream prelude lines separately for information. The gate measures line execution. It does not measure branch coverage or platform-specific native integrations.

See the [protocol revisions](../../docs/reference/protocols.md) for the exact Kehto web commit and NAP contracts. The transport follows [NIP-5D draft 2303 at c56ab13d](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md). The first valid handoff binds the verified document. Optional `shell.ready` only requests its environment.
