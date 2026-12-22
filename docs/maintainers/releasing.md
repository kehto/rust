# Release the Rust crates

[Release crates](https://github.com/kehto/rust/actions/workflows/release.yml)
runs on request from `main`. Its default mode, `dry-run`, needs no publishing credentials.
A push, pull request or tag cannot start a crates.io upload.

## Check the candidate

1. Set the version under `[workspace.package]` in the root `Cargo.toml`. Update
   the versions of the local dependencies under `[workspace.dependencies]` and
   refresh `Cargo.lock` with `cargo check --workspace`. Commit those files together.
2. Run the checks below from a clean checkout. Use Rust 1.99.1 with Clippy,
   rustfmt and llvm-tools-preview, cargo-llvm-cov 0.9.4 and Node 22.
3. Review the package contents and the API comparison in `target/parity-report.md`.
   Every public crate under `crates/` shares the requested version. The host
   example and test harnesses have `publish = false`.

```sh
npm ci --prefix docs
scripts/ci.sh
scripts/coverage.sh
cargo package --list -p kehto-shell
```

The source quality gate runs AIslop on the workspace, sample host, browser
harness and Web comparison scripts. Each scan must score 100/100 and run every
enabled engine. CI saves all four reports alongside the API comparison and
the full conformance report.

The [dependency checks](../guides/index.md#check-portability-and-dependencies)
run Cargo Audit and inspect both npm lockfiles. High and critical npm findings
block the release. Review the affected packages and rerun their tests after a
lockfile update.

The release tests package a temporary workspace offline. They exercise an
initial upload plan and a retry against a fixture registry index. They also
change a public function without bumping its version and build the dependent
crate again. The test
gate requires full line, branch and function coverage of the release planner,
the Rust coverage report check and both documentation checks. The docs
tests use local Git repositories to simulate missing or changed draft refs.

The workspace job runs `node scripts/release.mjs dry-run`. That [Cargo dry run](https://doc.rust-lang.org/cargo/commands/cargo-publish.html)
and the release planner each use a fresh temporary target directory. Cargo can
otherwise reuse local registry sources from an earlier candidate with the same
version. Coverage fails on any uncovered
instrumented Rust line or function. It also checks that every public crate and the host
example contributed lines to the report. Test harnesses and benchmarks
follow cargo-llvm-cov's standard exclusions. Playwright exercises Chromium,
Firefox and WebKit. The macOS job also runs Field desk in a native Swift
`WKWebView`. Chromium requires every executable line in the projection,
upstream prelude, local edits, example UI and bundled applet to run. The CLI
runs the full native profile and the minimal browser profile. Its browser
driver and live UI have a separate 100% JavaScript line coverage check.
Negative controls check the failures from 14 faults.

CI rebuilds the pinned Web reference and compares its output with the
committed vectors. It also regenerates the prelude, browser approval controls
and signed test fixtures in a temporary directory. The parity scripts and all
three generators must reach 100% line, branch and function coverage.

Once the candidate reaches `main`, open **Actions → Release crates → Run workflow**.
Select `main`, enter the exact version without a `v` prefix and choose `dry-run`.
The workflow checks every public package version and runs CI on that commit.

## First publication

Crates.io [requires an API token for a new name](https://crates.io/docs/trusted-publishing).
Use an account with a verified email address.

1. Check the [`crates-io` environment](https://github.com/kehto/rust/settings/environments).
   Only the `main` branch can deploy. Choose release reviewers if your team uses them.
2. Create a short-lived crates.io token with permission to publish new crates.
   Save it as the environment secret `CRATES_IO_BOOTSTRAP_TOKEN`.
3. Dispatch the same version with `bootstrap`. The job rebuilds the archives,
   reads the registry index and confirms that `main` still points at the
   tested commit. Cargo uploads the selected crates in dependency order.
4. Check the registry entries. Revoke the bootstrap token and remove its secret
   once the first release completes.

## Subsequent releases

Configure Trusted Publishing in the settings of **each** published crate.

| Field | Value |
| --- | --- |
| Repository owner | `kehto` |
| Repository | `rust` |
| Workflow filename | `release.yml` |
| Environment | `crates-io` |

Dispatch the next version with `trusted`. The workflow exchanges GitHub's OIDC
identity for a short-lived crates.io token. A missing publisher configuration
cannot trigger a fallback to the bootstrap secret.

## Resume an interrupted upload

Cargo [publishes a workspace in several uploads](https://blog.rust-lang.org/2025/09/18/Rust-1.90.0/).
If a rate limit or connection error interrupts a run, check the registry first.
Wait for the registry to reflect the accepted uploads and observe any retry
interval. Run the same mode for the same version and commit. The planner skips
a version only when its registry checksum matches the rebuilt archive and it
hasn't been yanked. A mismatch stops the release. Investigate before choosing a
new version. Published versions cannot be overwritten.

## Publish documentation

The repository uses [GitHub Actions as the Pages publishing source](https://docs.github.com/en/pages/getting-started-with-github-pages/configuring-a-publishing-source-for-your-github-pages-site).
The [Pages workflow](https://github.com/kehto/rust/actions/workflows/pages.yml)
builds the manual and rustdoc into `site/` on pushes to `main` or a manual run
from `main`. It deploys to the `github-pages` environment independently of
crate publication.
