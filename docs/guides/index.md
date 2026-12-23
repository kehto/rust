# Verification

Run the commands below from the Rust checkout. For a change to one crate,
start with its tests. For example, the intent tests replay the Web mock's
replies and pushes, then exercise delivery across a window replacement.

```sh
cargo test --locked -p kehto-mocks --test intents
```

Before opening a pull request, run the workspace, coverage, browser and Web
comparisons below. [Troubleshooting](./troubleshooting.md) covers common
failures. The [site runbook](./docs-site-runbook.md) covers documentation changes.

## Match the CI toolchain

The minimum Rust version is 1.95. CI tests that version on Linux and uses
1.99.1 for the other checks. Use Bash, Git and Node 22.23.5 or a newer 22.x
release with npm. The separate Web checkout uses pnpm 10.8.0.

```sh
rustup toolchain install 1.99.1 --profile minimal --component rustfmt,clippy,llvm-tools-preview
export RUSTUP_TOOLCHAIN=1.99.1
cargo install cargo-llvm-cov --version 0.9.4 --locked
npm ci --prefix docs
```

## Check the workspace

Use a clean checkout for the packaging step. Cargo refuses to package
uncommitted source changes.

```sh
scripts/ci.sh
scripts/coverage.sh
```

`scripts/ci.sh` checks formatting, compilation, Clippy, tests, native
conformance, source quality, docs, API comparisons and release metadata.
It also runs the ACL and conformance suites with their default features
disabled. It ends with a Cargo dry run that builds the public crates together
without uploading anything. To run just the dry run, use

```sh
node scripts/release.mjs dry-run
```

The script runs `cargo publish --workspace --locked --registry crates-io --dry-run`
in a fresh target directory. This keeps a previous build of the same version
out of the temporary registry when you change two dependent crates together.

`scripts/coverage.sh` fails if a public crate or either host example contributes no
instrumented lines or functions. It compares the exact counts in every file
and fails on a single uncovered line or function, even if the displayed
percentage rounds to 100%.
It uses cargo-llvm-cov's standard exclusions for tests and benchmarks and
explicitly includes both examples. Native tests run the same FLOW control methods that the browser imports through Wasm. Read `target/coverage.json` for per-file
totals and the terminal output for missed lines.

| Check | Evidence |
| --- | --- |
| Source quality | `scripts/quality.sh` requires AIslop 0.12.0 to score 100/100 separately for the workspace, Field desk, FLOW example, browser harness and Web comparison scripts. See `target/aislop*.json`. |
| Native conformance | `target/full.json` records the checks, outcomes and wire transcript. Review skipped checks and specification gaps even when the command succeeds. |
| Public names | `target/parity-report.md` lists Rust candidates for Web declarations. See [how to read the comparison](../parity.md). |
| Release planner | Offline tests package a temporary workspace and retry against a fixture index. [Release crates](../maintainers/releasing.md) explains the separate publishing workflow. |

## Compare with Web

Run `cargo test --locked -p kehto-parity` to replay the committed vectors.
To check that those vectors still match their source, use a fresh checkout
of [the pinned Web commit](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d).

```sh
web="$(mktemp -d)/web"
git clone --filter=blob:none --no-checkout https://github.com/kehto/web.git "$web"
git -C "$web" checkout --detach cce65053597a0145130761c2a3689e3a4649d55d
pnpm --dir "$web" install --frozen-lockfile
pnpm --dir "$web" build
sdk="$(mktemp -d)/sdk"
git clone --filter=blob:none --no-checkout https://github.com/napplet/web.git "$sdk"
git -C "$sdk" checkout --detach a13fa53547e782bab995919bf5b6b8508c148dc9
pnpm --dir "$sdk" install --frozen-lockfile --filter @napplet/core... --ignore-scripts
pnpm --dir "$sdk" --filter @napplet/core build
scripts/ci-parity.sh "$web" "$sdk"
```

The parity script builds rustdoc and compares the public API. It records
the Web snapshots in a temporary directory, then checks them against the
committed fixtures. To repeat only the comparison, run
`node scripts/parity.mjs check "$web"`.

The script also regenerates the prelude, FLOW expressions, approval controls and signed
projection vectors, then replays the Rust fixtures. The comparison and
generator tests enforce 100% line, branch and function coverage.

## Exercise the browser boundary

The Playwright setup builds the Rust fixture, Field desk and the
[FLOW Wasm host](../how-tos/flow.md). Use a Clang that targets WebAssembly.
If the system compiler lacks this target, set `CC_wasm32_unknown_unknown`
and `AR_wasm32_unknown_unknown` to your LLVM `clang` and `llvm-ar` paths.
On Linux, add
`--with-deps` to the install command to install browser system libraries.
The [Playwright CI guide](https://playwright.dev/docs/ci) lists the prerequisites.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
(
  cd tests/browser
  npm ci
  npx playwright install chromium firefox webkit
  npx playwright test --project=firefox
  npx playwright test --project=webkit
  npm run coverage
)
for profile in minimal full; do
  cargo run --locked -p kehto-cli -- conformance --profile "$profile" --browser --reporter json --out "target/${profile}-browser.json"
done
KEHTO_TEST_CHROMIUM=1 cargo test --locked -p kehto-conformance --test mutations
node crates/conformance/scripts/coverage.mjs
```

Run Chromium last in the Playwright suite because each run clears the
results directory. Open `tests/browser/test-results/projection-coverage.json`.
Every executable line in the browser scripts, upstream prelude, local edits,
FLOW assets, example hosts and bundled applet must run. Compare `target/minimal-browser.json`
and `target/full-browser.json` for evidence from each profile. The mutation test injects
14 faults, including six that require Chromium. Each fault must trigger
exactly the expected failures.

The last command checks the JavaScript bundled with the conformance CLI.
See `target/conformance-coverage.json` for line counts in the browser driver,
message observer, local UI server and report page. Each file needs 100%
executable line coverage.

## Run Field desk in a Swift webview

The macOS job loads the same signed applet in a native `WKWebView`.
On macOS 14 or later with Xcode and Swift 6, run the following from the
repository root.

```sh
cargo build --locked -p kehto-host-shell
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors tests/webkit/NativeHost.swift -o target/kehto-webkit-smoke
target/kehto-webkit-smoke target/debug/kehto-host-shell
```

The test runs without a window. It checks the private handshake, sandbox,
storage, theme update and remount, then closes the applet and stops the host.
If you set `CARGO_TARGET_DIR`, use that directory in place of `target/`
in the last two commands.

## Check portability and dependencies

The [CI workflow](https://github.com/kehto/rust/blob/main/.github/workflows/ci.yml)
also runs workspace tests on macOS and Windows. The CLI tests launch their
loopback UI with Node on all three platforms. To reproduce the minimum Rust
and dependency checks locally, install Rust 1.95.0 and cargo-audit 0.23.0.
The workflow linter uses Go. Install ShellCheck separately.

```sh
cargo +1.95.0 test --locked --workspace --all-features
cargo audit
npm audit --prefix docs --audit-level=high
npm audit --prefix tests/browser --audit-level=high
go run github.com/rhysd/actionlint/cmd/actionlint@v1.7.12
shellcheck scripts/*.sh
```

CI checks the Rust, documentation and browser dependency lockfiles separately.
The [npm audit threshold](https://docs.npmjs.com/cli/v10/commands/npm-audit/#audit-level)
blocks high and critical findings. Review lower-severity findings in the same
report. The npm checks work from a clean checkout before installing dependencies.
