---
phase: 02-integration-and-release-checks
status: passed
verified: 2026-12-22
requirements: [PKG-01, PAR-01, WEB-01, APP-01, TEST-01, DOC-01, SHIP-01]
---

# Integration and release verification

The local release checks passed. The first source push to `kehto/rust` matched the [local candidate d43c02e](https://github.com/kehto/rust/commit/d43c02efd070d6756749cf75ec4502e10d90360e) by full commit ID. The pull request and its Actions runs record subsequent revisions and hosted results. Release and Pages deployment are separate from source verification.

## Workspace

| Check | Result |
| --- | --- |
| Cargo | The workspace built, checked every target, passed Clippy with warnings denied and passed all-feature tests on Rust 1.95.0 and 1.99.1. The minimum compiler ran 1,291 tests including doctests. ACL and conformance also passed with default features disabled. |
| Rust coverage | A clean cargo-llvm-cov run exercised 47,490 of 47,490 instrumented lines and 6,108 of 6,108 functions, including Field desk. LLVM reported 99.22% region coverage. The gates measure lines and functions. |
| Source quality | AIslop scored 100/100 in each of four scans. All 30 automation and browser-binding tests passed. The gated verification scripts reached 100% line, branch and function coverage. |
| Packaging | Cargo built all eleven public archives in a dry run. An independent first-publication plan built the archives and read the crates.io index. No upload took place. A two-crate test reproduced stale sources on a second check of the same version and verified the isolated build fix. |
| Dependency and workflow checks | Cargo Audit, both npm audits, ShellCheck and actionlint passed. The source history scan flagged 13 fields in the mock Hashtree vectors. A fresh capture from Web reproduced every value. |

## Parity and conformance

The reference at [kehto/web cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d) passed build, type checks, 4,727 unit tests and the docs gate. Its Chromium suite passed 216 checks and skipped one opt-in external case.

All 19 cross-crate parity tests passed. The capture and generation checks reproduced the fixtures and browser assets. The comparison indexed 2,778 declarations across 23 typed import paths. It found 366 of 396 free functions by name, seven more through the browser module, and 758 of 1,024 callable members by name or receiver. The comparison checks every unmatched function and member for a migration note. A name match alone says nothing about behavior.

The [revision lock](../../../docs/reference/protocols.md) records five merged NAPs at `005a70fd3e3f80f8221219c298c3a74170735b82`, 39 draft heads, NIP-5D `c56ab13d448b9995db58885813e9901569a96218` and NIP-5A `79e6c6c145eb666566160e966e159c902ea1bba1`. The live revision check passed. The tests cover behavior under the pinned contracts, with the following limits.

| Full profile | Passed | Failed | Skipped | Spec gaps |
| --- | ---: | ---: | ---: | ---: |
| Native | 176 | 0 | 36 | 2 |
| Chromium | 195 | 0 | 17 | 2 |

The suites asserted semantics for 75 operations and tested another 43 at wire level only. The same [catalog finding](../../../docs/packages/conformance.md#read-the-current-catalog-finding) appears with and without NAP-SHELL. IDENTITY and UPLOAD have inconsistent result requirements. The published query types allow missing success data. CLASS, CONNECT and LLM wire surfaces are deferred because the tracked registry has no matching contract. The [parity guide](../../../docs/parity.md) covers other deliberate differences.

## Host and documentation

Chromium, Firefox and WebKit each passed 97 integration tests. The projection, prelude, approval controls, example and applet executed 2,267 of 2,267 measured lines. The conformance driver and UI executed 455 of 455. All 14 mutation controls produced the expected failures. The Swift WKWebView test exercised the signed example, storage, theme, remount and teardown on macOS. Tauri and Iced are integration patterns. External providers and platform IPC remain the embedding host’s responsibility.

The built manual passed checks for 59 pages and 11 packages. All 53 documentation examples ran. The browser suite passed nine lookup tests across the three engines. Local preview checks also covered search, rustdoc navigation and phone layout.

GitHub Pages is configured for Actions. Both deployment environments allow only the main branch. The [release guide](../../../docs/maintainers/releasing.md) covers the first upload and trusted publishing. Paja and shared documentation hosting are outside this release.
