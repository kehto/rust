---
id: 261222-sox
status: complete
---

# Verified publication text

Commits `04bf920` and `ded3149` address [issue 3](https://github.com/kehto/rust/issues/3) and [issue 6](https://github.com/kehto/rust/issues/6). The new synchronous and asynchronous resolvers let the host choose `PublicationText::Utf8Replacement` for the verified entry or `PublicationText::Web` to also match Web checks for current descriptions and named lineage. Existing sync, async, direct verification and custom decoding paths stay strict.

The pinned Web fixture comparison checks signed bytes and decoded text independently. Seven new signed events cover U+FEFF, U+0085, U+2028, U+2029 and controls. Rejected manifests never call the transport. Accepted events retain the original signed text and bytes. The two-file legacy fixture and index alias resolve in Web mode too.

| Check | Result |
| --- | --- |
| Focused crate on Rust 1.95 and 1.99.1 | Passed |
| Workspace tests, Clippy, docs, quality and package dry run | Passed |
| Workspace coverage | 47,549/47,549 lines and 6,115/6,115 functions |
| Pinned Web capture and parity suite | Passed |
| Firefox, WebKit and Chromium | 97 scenarios passed per browser on the entry decoding implementation |
| Native WKWebView | Passed |
| Browser profiles and mutations | Initial implementation passed 81 minimal and 195 full checks. Both profiles report two existing specification gaps. |

The protocol pins and default decoding policy are unchanged. No crates were published.
