# NIP-5D conformance policy

This port targets [NIP-5D draft 2303 at c56ab13d](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md) and the [web projection at 005a70fd](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/projections/web.md). The domain contracts and their exact revisions are in [the registry](../reference/protocols.md).

## Publication and identity

1. Match the requested snapshot, root or named event. Verify its ID and signature. A current publication must have exactly one valid `x` digest.
2. Hash the original HTML and require a match. Keep the verified bytes intact. Gateways, server hints, profile metadata, caches and screenshots can supply candidates only.
3. Derive the ACL identity from the verified d-tag and artifact hash. Keep the exact catalog key for decisions that also distinguish publications. Reject a supplied identity from a message.
4. Check every required domain before launch. Optional integrations can be absent. An incomplete required set refuses launch in this host.
5. Produce a fresh `srcdoc`. Older aggregate records may be read through the [legacy resolver](../migrations/NIP-5D-EVENT-SCHEMA.md). The browser projection rejects them.

## Two documents, two policies

The embedding document enforces `frame-src 'none'` before it creates a child. This blocks network navigation in the frame, including before the first load event. Set a no-referrer policy and avoid credentials in the parent URL. Mount only the verified copy via `srcdoc`. Set `sandbox="allow-scripts"`, leaving the child with an opaque origin. [MDN's iframe reference](https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/iframe#sandbox) describes the sandbox tokens.

The child receives a CSP as its first head element, the realm protections and `window.napplet` before its own scripts. Reject nested browsing contexts and markup that can initiate unapproved resource hints. The namespace contains only exposed properties. There is no injected signer, raw encryption API or native IPC handle.

## One channel for one document

Accept one `napplet.hello` from that iframe's exact window with exactly one fresh transferred port. Close transferred ports on an invalid hello. An unrelated window cannot take over a mount. Carry all subsequent domain traffic on that port. Envelope type and direction must match the [owning NAP](../reference/protocols.md). Unknown requests receive no wire response.

If exposed, [NAP-SHELL](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-SHELL.md) provides readiness and service names. Install its receiver before sending `shell.ready`. Retain the first trusted `shell.init` only. The optional exchange grants no new access.

## Revocation

Close the port, remove the iframe and retire the exact Rust registration for a faulty bootstrap, a second hello or load, another window-level message from the mounted child, a nested context, a port error, a closed channel, removal or host shutdown. Reopening starts from a new frame. Never recycle a port for a successor.

The embedding application must handle native close and reload signals too. A browser cannot report every navigation race. Keep the parent policy, markup checks, in-realm guards and per-message checks together. Verify the behavior in every supported engine.

## Draft binary processing

[FLOW](../how-tos/flow.md) is a local, opt-in draft on the authenticated
port. Ordinary NIP-5D envelopes remain JSON. Binary FLOW requires
[draft 166](https://github.com/napplet/naps/pull/166) and a matching
NIP-5D wire format revision before it can claim conformance. The browser
tests exercise the proposed behavior independently of the CLI profiles.

## Regression evidence

| Check | Location |
| --- | --- |
| Manifest and cache integrity | `crates/nip/tests/` |
| Realm, CSP and bootstrap source | `crates/shell/tests/projection.rs` and `crates/shell/src/projection/binding.test.mjs` |
| Grant changes, stale replies and admission | `crates/shell/tests/bridge/` and `crates/runtime/tests/` |
| Browser enforcement with signed bytes | `tests/browser/specs/loading.spec.mjs`, `transport.spec.mjs` and `namespace.spec.mjs` |
| Cross-language replay | `tests/parity/` and [comparison instructions](../parity.md) |

Keep tests for both the ordinary call and a rejected or retired path. When a contract changes, check the services, mocks, browser module, CLI target and example for consumers. Document compatibility decisions and removal conditions in the [register](../compatibility.md).
