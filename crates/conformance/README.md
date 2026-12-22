# kehto-conformance

Use `kehto-conformance` to evaluate a Nostr applet host and render the evidence.
The result follows schema 1 of `@kehto/conformance`. The same run drives the
terminal, JSON and JUnit reporters. A skipped check or specification gap never
counts as a pass.

## Read a saved report

```rust
use kehto_conformance::{ConformanceRun, ReporterName, format_report};

fn render(json_source: &str) -> serde_json::Result<String> {
    let run: ConformanceRun = serde_json::from_str(json_source)?;
    Ok(format_report(&run, ReporterName::Junit))
}
```

Set `default-features = false` to use the result model and reporters without
linking the Kehto host crates.

## Reproduce the comparison

The fixtures come from [kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/conformance).
After installing the web workspace and running `pnpm build` there, use Node 24
or later to run the comparison from the Rust workspace.

```sh
node crates/conformance/scripts/sync-web.mjs /path/to/kehto-web
cargo test -p kehto-conformance --no-default-features
git diff -- crates/conformance/fixtures crates/conformance/tests/web crates/cli/tests/web-args.json
```

The script runs the web reporters and CLI parser, then captures the wire
requests, check definitions and operation inventory. It fixes the clock to the
reference publisher's timestamp so fixture updates can be reviewed. The Rust
tests read web JSON, compare terminal and JUnit output byte for byte and check
the JSON structure independently of key order.

The authority map records NIP-5D PR 2303 at `c56ab13` and merged NAPs at
`005a70f`. Draft references are pinned individually. NAP-KEYS follows PR 9 at
`f3292a1`, which retains the recorded wire table. The web catalog's LLM extension
is outside this port's tracked contract set.
