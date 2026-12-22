# Troubleshooting

Find the first failed check in the [verification run](./index.md). A missing
report often means an earlier build stopped before that report was written.

## A local change has no effect

Check which crate and executable the host uses. The paths in this tree
should point to the Rust checkout you edited.

```sh
cargo tree --locked -p kehto-host-shell --depth 1
cargo run --locked -p kehto-host-shell -- --port 0
```

Stop the old process and open the new launch URL in the parent tab. Each
launch has a fresh key. Keep the fragment private when sharing a reproduction.

## The Web comparison rejects the checkout

`Check out the pinned web revision` means the commit differs.
`Use a clean web source tree` means the checkout has local edits in a
package source, manifest, build input or lockfile. Inspect the tree used
by the [comparison commands](./index.md#compare-with-web).

```sh
git -C "$web" rev-parse HEAD
git -C "$web" status --short
```

Preserve local work and compare against a fresh checkout. A clean tree
can still contain stale build output. Rebuild with the pinned lockfile
before investigating the first differing capture. For a wire mismatch,
read the [protocol revision](../reference/protocols.md) and review
[documented differences](../parity.md) before changing any fixture.

## A signed example fails to open

Field desk embeds `examples/host-shell/applet/index.html` and the matching
`manifest.json`. An editor changing line endings or adding a trailing newline
can break the signed digest. Check both files together.

```sh
git diff -- examples/host-shell/applet
cargo test --locked -p kehto-host-shell
```

[Verify the original bytes](../how-tos/verify-gateway-artifact.md) before
adding the host's prelude. If verification succeeds but the page is silent,
[trace the private port handoff](../how-tos/debug-postmessage.md). Keep
`sandbox="allow-scripts"`. Check that the host granted and supplied the
requested domain and that replies target the current document.

## Playwright cannot launch a browser

The browsers belong to the Playwright version in `tests/browser/package-lock.json`.
Install from that directory after a lockfile change. To isolate one engine,
run its project alone.

```sh
(
  cd tests/browser
  npm ci
  npx playwright install chromium
  npx playwright test --project=chromium
)
```

On Linux, use `npx playwright install --with-deps chromium` when the error
names a missing system library. A failed test retains a trace under
`tests/browser/test-results/`. In CI, download the corresponding
`browser-chromium`, `browser-firefox` or `browser-webkit` artifact.
Inspect traces locally before sharing them because they can contain page data.

## Coverage reports an omitted crate or missing lines

Check `cargo llvm-cov --version` and `rustup show active-toolchain`. The
workspace uses cargo-llvm-cov 0.9.4 and the matching toolchain's
`llvm-tools-preview` component. Run `scripts/coverage.sh` from the root to
include Field desk and inspect the final per-package line counts.

For a faster Rust iteration, isolate the crate's coverage output from the
workspace run.

```sh
CARGO_LLVM_COV_TARGET_DIR="$PWD/target/cov-mocks" \
  cargo llvm-cov --locked -p kehto-mocks --no-cfg-coverage --show-missing-lines
```

If Chromium reports an unknown prelude or a missing patch line, compare
the generator, pinned Web source and
`crates/shell/src/projection/vendor/patch-lines.json` with
`node crates/shell/src/projection/check-maintainers.mjs "$web"`.
Then rerun `npm --prefix tests/browser run coverage`.

## A conformance command succeeds with skips

Read the report's `summary` and individual `checks`. A skipped probe can
depend on an unadvertised domain or a browser. A `spec-gap` result records
an unresolved contract question. Inspect its `detail` and `authority` fields.
An error-severity failure exits with status 1. Invalid arguments, harness
errors and report write failures exit with status 2.

## The documentation build or package dry run fails

A missing README, stale version row or broken API link can stop the docs
check. Use the [site runbook](./docs-site-runbook.md) to isolate it.
For a dirty package, inspect `git status --short` and commit the intended
files on the feature branch before rerunning the [release checks](../maintainers/releasing.md).
