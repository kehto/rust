---
id: 261222-sox
mode: quick
---

# Decode verified entries with explicit UTF-8 replacement

Fix [issue 3](https://github.com/kehto/rust/issues/3). The signed `badutf.json` fixture and byte `ff` produce U+FFFD under the pinned Web resolver and an error under Kehto Rust.

1. Add an explicit mode for sync and async resolution. Preserve strict defaults, custom decoder checks, the verification order, signed bytes, cache integrity and the public options struct.
2. Compare the signed fixture against the pinned Web resolver. Exercise malformed sequences, BOM handling, failed signatures and digests, cache reads and both resolver paths.
3. Document the host choice, run crate and workspace gates, capture evidence and open a focused pull request.

The protocol pins, message formats, grants, projection and release versions stay unchanged.

## Follow-up for [issue 6](https://github.com/kehto/rust/issues/6)

A comparison of signed current manifests identified differences in ECMAScript whitespace and line terminators. Keep the existing strict paths and their defaults. Extend the opt-in text policy to check description presence and named lineage using the pinned Web rules. Keep entry-only replacement available independently.

Check the same signed fixtures through the pinned Web library, synchronous and asynchronous Rust resolution, including verification order and unchanged strings. Replay valid legacy aggregates and index aliases. Document the compatibility choice and rerun the gates.
