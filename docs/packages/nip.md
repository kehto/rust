# Nostr publication and discovery

Use `kehto-nip` to verify a signed applet, resolve immutable content and read Nostr discovery events. It works independently of a shell or relay pool. You provide downloads, event selection and signer operations.

| Package | `kehto-nip` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/nip`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/nip) |
| Reference | [Rust API](/api/kehto_nip/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/nip) |

## Choose an entry point

| Task | Rust API |
| --- | --- |
| Inspect a manifest for discovery | `parse_napplet_manifest` |
| Validate an event and candidate bytes | `verify_artifact` |
| Download and verify with optional caching | `ResolveNappletOptions`, `resolve_napplet` and `resolve_napplet_async` |
| Try a set of storage hints | `fetch_blob` or `fetch_blob_async` |
| Retain verified blobs | `open_napplet_artifact_cache` |
| Read an older path-based publication | `compute_aggregate_hash` and `verify_aggregate` |

Parsing is useful for filtering. Only the verified result belongs in a browser launch. Its `bytes()` preserve the original document. `artifact_hash()` identifies the build. `catalog_id()` identifies the signed publication. Use both where the policy distinguishes a root and a snapshot with the same bytes.

To [route an intent](../how-tos/intent-handoff.md), pass `artifact.manifest()` to `kehto_services::manifest_to_intent_catalog_entry`. A `z` tag advertises a role. An `i` tag names the exact action it handles. Both must refer to the same role.

## Related NIPs

- **NIP-51** parses public lists and allows host-mediated decryption of private items.
- **NIP-65** tracks the inbox and outbox relay declarations used when selecting destinations.
- **NIP-66** aggregates relay discovery reports. A report remains a hint until the host decides to use it.
- **NIP-89** reads handler information and recommendations. An advertised capability cannot grant a running document access.

Verify signatures before using the authority of a publisher. Treat embedded URLs as untrusted. For source archives, check the signed digest before opening them. For presentation media, decode only the bytes verified by `verify_presentation_media_bytes`.

Read [gateway verification](../how-tos/verify-gateway-artifact.md), [cache implementation](../how-tos/implement-napplet-artifact-cache.md) and [schema migration](../migrations/NIP-5D-EVENT-SCHEMA.md).
