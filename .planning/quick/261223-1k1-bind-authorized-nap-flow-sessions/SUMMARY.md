# Bind authorized NAP-FLOW sessions

The [plan](./PLAN.md) is implemented on `feat/nap-flow`. The runtime
checks the live session, bounds control traffic and outstanding inputs,
and retires requests before notifying the local consumer. The browser
projection retains values on the original authenticated port. The guest
binding and inspector come from [napplet/web at a13fa535](https://github.com/napplet/web/tree/a13fa53547e782bab995919bf5b6b8508c148dc9).
The [integration guide](../../../docs/how-tos/flow.md) explains the
Wasm example and the limits of the draft.

## Local verification

The latest guest pin passed 77 focused Rust tests, 13 Node binding cases,
byte-for-byte regeneration and the browser and release Wasm checks below.
The other rows record the preceding full run with the same Rust sources.

| Gate | Result |
| --- | --- |
| `scripts/ci.sh` | 1,309 workspace tests including doctests, 13 ACL and 34 conformance tests without default features, 31 Node tests. All passed. Rust formatting, Clippy, docs and 11 package dry runs passed. |
| `scripts/coverage.sh` | 1,087 native tests, 47,894/47,894 instrumented source lines and 6,160/6,160 functions in 11 public crates and both host examples. The FLOW host contributed 111 lines and 16 functions. |
| `scripts/ci-parity.sh` | 19 Rust cases, 12 Node cases and regeneration from both pinned repositories passed. The generators and comparison helpers reached 100% measured lines, functions and branches. |
| Browser | Chromium passed 113/113 cases and covered 2,778/2,778 measured lines. |
| Release Wasm | The documented release build passed all 16 FLOW cases in each browser engine. |
| Conformance | Both mutation tests passed. The conformance driver and UI covered 455/455 measured lines. Profile details appear below. |
| Documentation | Source and generated checks verified 60 pages and 11 crates. The documentation harness passed 53 doctests and the manual passed three browser checks. |
| Quality | AIslop scored 100/100 on all five targets. Wasm Clippy, ShellCheck and actionlint passed. |

| Existing profile | Passed | Skipped | Specification gaps | Failed |
| --- | ---: | ---: | ---: | ---: |
| Native full | 176 | 36 | 2 | 0 |
| Browser minimal | 81 | 131 | 2 | 0 |
| Browser full | 195 | 17 | 2 | 0 |

All six reported gaps are the two `catalog/package-field-drift` variants
in each profile. The existing profiles and pinned Kehto Web comparison
predate FLOW. The separate FLOW cases execute both the verified document
and Rust control API in real browsers. The Web binding requires draft 166
and matching NIP-5D wire wording before a binary conformance claim.

Local verification covers native Rust controls and the compiled Wasm
bridge in browsers. Hosted portability checks and the native WKWebView
job remain for CI. No release or registry upload was requested.
