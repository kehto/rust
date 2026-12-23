# Web INC typed array support

[Issue #2](https://github.com/kehto/rust/issues/2) records the difference between the pinned Web binding and the default Rust binding.

## Result

A host can select `TypedInc` for signed Web documents, measure the received snapshot with `WEB_INC_JS`, and lend it to `IncRuntime::handle_projected_message`. The control envelope contains no payload handle. The endpoint, capability, membership and lifecycle checks remain in Rust. Default JSON callers keep the same API and byte ceiling.

## Verification

| Check | Result |
| --- | --- |
| Rust coverage | 47,593/47,593 executable lines and 6,123/6,123 functions. Region coverage 99.22%. |
| Web comparison | Exact type, byte offset, length and backing bits matched the pinned Web prelude. The parity and binding regeneration checks passed. |
| Browser | All 100 tests passed on each of Chromium, Firefox and WebKit. Chromium executed every instrumented line. |
| Conformance | Native full 176 passed, 36 skipped. Browser minimal 81 passed, 131 skipped. Browser full 195 passed, 17 skipped. All profiles had zero failures and two catalog field-drift results. The mutation checks passed. |
| Native WebKit | The offscreen private handshake, sandbox, storage, theme, remount and teardown passed. |
| Supplemental check | A separate wasm-bindgen host routed nested typed views and an oversized channel through three signed Chromium frames using both main-thread and worker placement. |
| Workspace | Format, Clippy, tests, docs, quality checks, audits and package dry run passed for the workspace. The three documentation UI checks passed. |

The catalog gaps concern the identity profile and upload result tables. They limit broad conformance claims. The graph omitted generated vendor files and could not resolve some calls. Source reads, pinned regeneration and tests checked those paths directly.

## Limits

Typed array support requires compatible endpoints. Ordinary attached ArrayBuffers can back views. Shared memory, bare buffers and DataView stay outside this model. The checked-in browser fixture keeps the clone in the trusted parent and routes through a native Rust queue. The supplemental Wasm check covers host placement only.
