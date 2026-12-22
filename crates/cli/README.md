# kehto-cli

Run `kehto conformance` to check how the Rust host loads a signed applet,
delivers messages and enforces grants. Each run tests the host with and
without the optional shell domain.

## Install

From the Kehto Rust workspace, use Rust 1.95 or later.

```sh
cargo install --locked --path crates/cli
kehto conformance --profile minimal
```

To run the same checks without installing the executable, use
`cargo run -p kehto-cli -- conformance --profile minimal`.

## Choose a report

```sh
kehto conformance
kehto conformance --domain storage --domain inc --reporter json
kehto conformance --reporter junit --out conformance.xml
```

The default `full` profile uses deterministic services. The `minimal` profile
uses the built-in host capabilities. Repeat `--domain` to focus on specific
operations. Core and shell checks still run. JSON includes the transcript,
the pinned specifications and the evidence behind each result.

| Exit code | Meaning |
| --- | --- |
| `0` | No error-severity failure, or the live report closed normally |
| `1` | An error-severity check failed or the command name was unknown |
| `2` | Invalid options, harness failure or report output error |

Review skips and specification gaps separately. Neither counts as a pass.

The legacy Firewall check starts a disposable runtime per variant. Expect
`FW-RUNTIME-LEGACY-GATE-001` on stderr once per runtime that exercises this
gate. Reports on stdout stay machine-readable.

## Include Chromium

Native runs require only the executable. They mark browser observations as
skipped. To include the iframe sandbox, script order and private port checks,
run these commands in a project with Node.js 22 or later.

```sh
npm install --save-dev playwright@1.66.1
npx playwright install chromium
kehto conformance --browser --profile minimal
```

The CLI bundles the browser driver. It looks for `playwright` or
`@playwright/test` in the working directory or the workspace's `tests/browser`.
Use `--ready-timeout` and `--settle` to adjust waits in milliseconds.

## Inspect a live run

```sh
kehto conformance --ui --no-open --domain theme
```

The UI needs Node.js 22 or later. Open the printed loopback URL to filter
results, inspect evidence and rerun checks. Omit `--no-open` to launch the
default browser. Add `--browser` to include Chromium probes. Use `--port` to
choose a local port. By default the OS assigns one.

The page reruns checks when the executable changes. `--exec` accepts a trusted
local shell command to run alongside the UI. Press Ctrl+C to stop both.
Embedding hosts can use `kehto_conformance::cli::start_live_ui_with` for
custom logging, per-client event streams and a rebuild counter.

Run `kehto conformance --help` for all options. To run the same checks
against your own host, implement the target interface in
[kehto-conformance](https://kehto.github.io/rust/).
