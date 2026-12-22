# kehto-parity

This private workspace package tests how Kehto crates work together. Run `cargo test --locked -p kehto-parity` from the workspace root. No web checkout is needed to replay the committed fixtures.

- `fixtures/behavior.json` records observations from a pinned build of kehto/web. The scenarios in `web/` use the signed artifacts in `crates/nip/tests/fixtures`.
- `tests/web.rs` verifies the signatures and replays the traces through the Rust APIs. The storage and shortcut tests record differences in manifest isolation and duplicate key bindings.
- `fixtures/api.json` records exported web declarations. Run `cargo doc --locked --workspace --no-deps --all-features` followed by `node scripts/parity.mjs audit` to compare them with rustdoc.

See [Web and Rust parity](../../docs/parity.md) for reproduction commands, package comparisons and intentional differences.
