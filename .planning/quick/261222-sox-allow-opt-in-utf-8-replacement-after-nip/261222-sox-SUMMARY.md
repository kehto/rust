---
id: 261222-sox
status: complete
---

# Verified entry text

Commit `04bf920` adds `EntryDecoding::Utf8Replacement` to an explicit pair of resolver entry points. Existing sync, async, direct verification and custom decoding paths stay strict. The Web fixture comparison checks the original byte and the decoded text independently.

| Check | Result |
| --- | --- |
| Focused crate on Rust 1.95 and 1.99.1 | Passed |
| Workspace tests, Clippy, docs, quality and package dry run | Passed |
| Workspace coverage | 47,524/47,524 lines and 6,111/6,111 functions |
| Pinned Web capture and parity suite | Passed |
| Firefox, WebKit and Chromium | 97 scenarios passed per browser |
| Native WKWebView | Passed |
| Browser profiles and mutations | Minimal 81 passed, full 195 passed. Both profiles report two existing specification gaps. |

The protocol pins and default decoding policy are unchanged. No crates were published.
