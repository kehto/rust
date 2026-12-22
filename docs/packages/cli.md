# Kehto CLI

Install the `kehto` binary or run it directly from the workspace. Its conformance command produces terminal, JSON and JUnit reports and can open a local results UI.

| Package | `kehto-cli` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/cli`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/cli) |
| Reference | [Rust API](/api/kehto_cli/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/cli) |

## Run from the checkout

```sh
cargo run --locked -p kehto-cli -- conformance --profile minimal
cargo run --locked -p kehto-cli -- conformance --domain storage --domain inc --reporter json --out report.json
```

Core and shell checks still run with a domain filter. For repeated use, install the checkout with `cargo install --locked --path crates/cli` and run `kehto conformance --help`.

## Add browser observations

Install Node 22 and the test browser. Run from the workspace root so the harness can locate Playwright in `tests/browser`.

```sh
npm ci --prefix tests/browser
(cd tests/browser && npx playwright install chromium)
cargo run --locked -p kehto-cli -- conformance --browser --reporter junit --out browser.xml
```

The browser target exercises the DOM and channel in Chromium. The [engine matrix](../guides/index.md) also tests Firefox and WebKit. A native run leaves observations that require a browser marked as skipped.

## Inspect a run

```sh
cargo run --locked -p kehto-cli -- conformance --ui --port 3030 --no-open
```

Open the printed loopback address. Review variant, message, result and authority together. Use the rerun control after a code change. Press Ctrl-C in the terminal to stop the server. An optional `--exec` runs a local command. Use it only with trusted input.

The CLI exits with `0` when there are no error-severity failures, `1` on those failures and `2` for usage or harness errors. Always inspect the [summary](./conformance.md) for gaps and skipped checks.
