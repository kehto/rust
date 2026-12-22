# kehto-conformance

Check how a Nostr applet host verifies a publication, binds a private port,
routes requests and releases a closed endpoint. Each scenario runs against
fresh endpoints with the optional shell domain present and absent. The
terminal, JSON and JUnit reporters share one result model.

## Run a host

From a Rust project, add the crate from a local checkout.

```sh
cargo add --path /path/to/kehto-rust/crates/conformance
```

```rust
use kehto_conformance::{RunOptions, create_kehto_target, format_pretty, run_conformance};

let mut host = create_kehto_target();
let run = run_conformance(&mut host, RunOptions::default()).expect("boot Kehto");
println!("{}", format_pretty(&run));
assert_eq!(run.variants.len(), 2);
```

The `full` profile installs deterministic services. `minimal` exercises the
built-in identity, storage, INC and theme domains. The first-party target
uses verified HTML and signed fixture manifests. Relay publication uses an
ephemeral in-memory account. Mock service replies can include simulated
events. No test publishes to a public relay or needs a user account.

Use `RunOptions.domains` to narrow the operation catalog. Core and shell checks
still run. To replace a service before the host advertises its domains, pass
a setup function to `KehtoTarget::with_runtime`.

## Attach another host

Implement `ConformanceTarget` to boot a fresh `TargetSession` for each variant.
A session admits signed probes, prepares requests with host-assigned values,
returns actual deliveries and retires endpoints. Keep `control` and `trigger`
on the trusted host side. They let a test drive events such as a disconnection
without granting an applet administrative access.

Use `CollectContext::anchor` to select a correlated request for a liveness
check. `pick_anchor` prefers storage, then theme, then identity, regardless of
the operation filter. The wire scenario skips hosts that expose none of these.
The built-in target records the identity from the runtime session registry
through its trusted `frame.identity` control.

Use `run_conformance_with` for an explicit list of scenarios and a callback
after each check. Disable the default `kehto` feature to use the engine,
fixtures and reporters independently of the first-party runtime.

## Include the browser

Browser-only checks are skipped on a native run. Use `KehtoTarget::with_browser`
or the `kehto` command to observe the sandbox, prelude, receiver order and
retained environment in Chromium. The CLI bundles the driver. It needs Node.js
22 or later, Playwright and its Chromium installation.

```sh
npm install --save-dev playwright@1.66.1
npx playwright install chromium
kehto conformance --browser --reporter json --out report.json
kehto conformance --ui --browser --no-open
```

The driver passes each signed document through the Rust bridge. It records
the actual private-port traffic and receiver counts. Native domain probes
exercise the same runtime without requiring a browser adapter.

Chromium tries each bootstrap fault in a separate signed document. It sends
a hello with no port, a hello with two ports and a different window message
with one port. Each fault must retire the frame before the genuine bootstrap
can bind it. Three further documents prove that a second hello, another
window message or a replacement retires a working port. Reports preserve
the per-document observations and the Rust revocation reason.

An unregistered sibling attempts its own handoff and requests. A passing
browser result requires evidence of the unknown source, a completed probe,
no replies and no dispatch. The sibling has no Rust registration or grants.

## Drive a signed probe

Pass a session, a `ProbeSpec`, a `ProbePlan` and your `RunOptions` to
`ProbeRun::load`. The run holds one endpoint until you drop it. Rust sends
requests through the host bridge and forwards replies to the signed fixture
when a browser is attached. The plan never changes the signed HTML.

| Step | What it does |
| --- | --- |
| `send` | Sends one envelope and queues replies for this endpoint. |
| `expect` | Removes the first reply with matching top-level fields. Records `null` if none matches. |
| `quiet` | Records all remaining replies in arrival order and clears the queue. |
| `mark` | Records a name that `wait_mark` can stop at. |
| `waitSignal` | Pauses until the host calls `signal` with the same name. |

`ProbeRun::report` returns `None` while waiting for a signal. Call it again
after signalling to continue. The Rust plan supports these five steps.
It rejects unknown fields, JavaScript method calls, property access and
timer instructions. Use a host-specific browser test for those operations.

With Chromium attached, `ProbeRun::forge` posts a diagnostic message from
the private harness parent or a sibling. `TargetSession::load_rogue` runs
a separate unregistered frame with a send-and-quiet plan.
`TargetSession::load_faulted_probe` tries one `BootstrapFault` in a fresh
document. Both session methods return `None` without a browser.

## Embed the live report

`cli::start_live_ui_with` accepts an installed `kehto` path, CLI options and
`LiveUiOptions`. Set `log` to receive lifecycle notices and `events` to
observe each server-sent event stream. The callback receives an `EventClient`
with `write` and `end` methods. Return a cleanup callback to release client
state on disconnect or shutdown. The UI counts debounced rebuild notices in
`LiveUi::reruns()` once per rebuild, regardless of listener count.

The built-in page listens on `/changes`. Custom clients can subscribe to
named `rerun` events on `/events`. Both streams stay on loopback. Keep
callbacks brief so the event reader can continue serving other listeners.

## Read the evidence

Schema 1 follows `@kehto/conformance`. The transcript orders requests, replies
and pushes across both variants. Each check records its status, severity,
authority and detail. `run.ok` is false when an error-severity check fails.
Review warnings, skips and specification gaps separately.

- **Wire coverage** checks the response type, correlation and lifecycle.
- **NAP assertions** check specific rules against a pinned revision. For
  example, the Rust target also checks that adding and removing a public key
  preserves unrelated mute-list tags under [NAP-LISTS PR 68](https://github.com/napplet/naps/blob/7cf00cdb7bca6bb59dc5ef082e9fe8ac9278fa46/naps/NAP-LISTS.md).
- **Specification gaps** preserve contradictions between the wire table and
  prose for `identity.getProfile.result` and `upload.upload.result`. Successful
  native replies must still include their data. See the [identity amendment](https://github.com/napplet/naps/pull/155)
  and [upload draft](https://github.com/napplet/naps/blob/f5cc981e527e2cc1572793a7a6e5082e5271ac49/naps/NAP-UPLOAD.md).
- **Package comparisons** retain the [reported field differences](https://github.com/napplet/web/issues/383)
  for `@napplet/nap@0.45.1`. The Rust suite fails a successful upload query that
  omits `info` or `status`.

Read saved JSON and render a new report without rerunning the host.

```rust
use kehto_conformance::{ConformanceRun, ReporterName, format_report};

fn render(json_source: &str) -> serde_json::Result<String> {
    let run: ConformanceRun = serde_json::from_str(json_source)?;
    Ok(format_report(&run, ReporterName::Junit))
}
```

## Reproduce the web comparison

The fixtures come from [kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/conformance).
After installing the web workspace and running `pnpm build` there, use
Node 22.23.5 or later to compare the fixtures from the Rust workspace.

```sh
node crates/conformance/scripts/sync-web.mjs /path/to/kehto-web --check
cargo test -p kehto-conformance --no-default-features
cargo test -p kehto-conformance
```

Omit `--check` to refresh the fixtures. The script runs the web reporters and
CLI parser and captures the signed publications, request cases, check
definitions, negative controls and operation inventory. Rust tests compare
terminal and JUnit output byte for byte and JSON independently of key order.

The authority map records NIP-5D PR 2303 at `c56ab13` and merged NAPs at
`005a70f`. Draft references are pinned individually. NAP-KEYS follows PR 9 at
`f3292a1`, which retains the recorded wire table. The web catalog's LLM
extension is outside this port's tracked contract set.

## Check the suite itself

Use `KehtoTarget::with_tamper` for a custom negative control. Implement
`KehtoTamper` to change the reported capabilities, inspect the prepared
document, filter requests or alter replies on a disposable test host.
The signed input stays unchanged. Release deferred messages with
`session.trigger("frame.releaseDeferred", &json!({"endpoint": "test"}))`.
`TargetSession::revocations` lists actual host revocations in order.
Native records omit `frameRemoved` because they have no DOM.

The legacy Firewall check opens a fresh `TargetSession::open_legacy_firewall`
for each variant. It blocks one authenticated endpoint at a time. The test
compares `firewall.rejections` and `backend.calls` before and after the
request, including handlers that send no reply. The scoped runtime emits
`FW-RUNTIME-LEGACY-GATE-001` once on first use. New hosts should configure
scoped permissions and separate rate limits. A target without this historical
gate skips the check.

`create_mutation` selects one of 14 named faults. Apply it with
`KehtoTarget::with_mutation` and inspect `Mutation::applied`. Each control
must produce exactly the failure set recorded by the web suite. Run all 14,
including the six Chromium controls, from the workspace root.

```sh
npm ci --prefix tests/browser
(cd tests/browser && npx playwright install chromium)
KEHTO_TEST_CHROMIUM=1 cargo test -p kehto-conformance --test mutations
node crates/conformance/scripts/coverage.mjs
```

The coverage command builds the CLI with the locked dependencies, exercises
the browser driver and UI in Chromium and writes
`target/conformance-coverage.json`. It checks V8 line counters for the driver,
the early observer, the UI server and the inline report controls.
