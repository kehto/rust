---
phase: 02
slug: integration-and-release-checks
status: validated
nyquist_compliant: true
wave_0_complete: true
created: 2026-12-22
---

# Integration validation

## Test infrastructure

The workspace uses Cargo integration tests, rustdoc, cargo-llvm-cov, Node's test runner, Playwright and one Swift host test. The [verification guide](../../../docs/guides/index.md) pins the tools. Use the affected crate's tests after a local change and repeat the integration gates at each release candidate.

## Verification map

| Task | Requirement | Observable behavior | Automated checks |
| --- | --- | --- | --- |
| 1 | PKG-01, WEB-01 | A service receives only eligible deliveries. Registration replacement and revoked operations cannot address the next document. | `cargo test --locked -p kehto-runtime -p kehto-shell` including `permissions_races`, `providers` and `placement_wake` |
| 2 | DOC-01 | The manual contains every public crate and its version. Copyable examples compile. A lookup opens the right Rust declaration on Pages. | `scripts/docs.sh`, `scripts/ci-docs.test.mjs` and `npm --prefix tests/browser run test:docs` |
| 3 | PAR-01 | Web declarations, real signed bytes, captures, negative controls and account state reproduce across hosts. | `scripts/ci-parity.sh`, `tests/parity/tests`, `kehto conformance --browser` and `crates/conformance/tests/mutations.rs` |
| 4 | TEST-01, APP-01 | Formation of the private channel, domain grants, remounts, rejection, storage and teardown hold in a real browser. Every instrumented Rust line and function runs. | `scripts/ci.sh`, `scripts/coverage.sh`, `tests/browser/specs`, `tests/webkit/NativeHost.swift` and the two JavaScript line gates |
| 5 | SHIP-01 | The public archives compile together. A resumed upload cannot overwrite a different version. | `cargo publish --workspace --locked --registry crates-io --dry-run`, `scripts/release.test.mjs`, actionlint and ShellCheck |
| 6 | SHIP-01 | The remote source branch and PR head identify the reviewed tree. | Compare `git rev-parse HEAD` with `git ls-remote` and `gh pr view`, then inspect `gh pr checks` |

## Scope and sign-off

Each task has an automated check. Local tests cover the submitted code, including its own host and deterministic providers. The feature PR leaves publication and deployment to the release workflow and a push to the default branch. Hardware integration, app-specific native IPC, credentials and release reviewer policy remain deployment choices for their owners.

The validation records the test paths and commands. The verification report records the outcome for the release candidate. A passing suite cannot resolve contradictory upstream protocol text.
