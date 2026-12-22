# kehto-nip

Resolve a signed napplet manifest into the exact bytes a shell can load.
The host supplies the Nostr event and chooses where to fetch files.
Kehto checks the event ID, signature and every artifact hash before returning
a `VerifiedArtifact`. The crate has no relay connection or webview of its own.

## Quick start

From a Rust app with a local checkout of Kehto, add the crate by path.

```sh
cargo add --path /path/to/kehto-rust/crates/nip
```

If a gateway already delivered the HTML, verify it against the signed event
before passing it to the shell.

```rust
use kehto_nip::{NostrEvent, ResolutionResult, VerifiedArtifact, verify_artifact};

fn load(event: &NostrEvent, html: &[u8]) -> ResolutionResult<VerifiedArtifact> {
    let artifact = verify_artifact(event, html)?;
    assert_eq!(artifact.bytes(), html);
    Ok(artifact)
}
```

For a network load, supply a callback that accepts the signed hash and
the publisher's server hints. This example tries servers in order, skipping
failed requests and responses with the wrong digest.

```rust
use kehto_nip::{
    NostrEvent, ResolutionResult, ResolveNappletOptions, VerifiedArtifact,
    fetch_blob, resolve_napplet,
};

fn load(
    event: &NostrEvent,
    mut download: impl FnMut(&str) -> std::io::Result<Vec<u8>>,
) -> ResolutionResult<VerifiedArtifact> {
    let options = ResolveNappletOptions::new(event, |hash, servers| {
        fetch_blob(servers, hash, &mut download)
    });
    resolve_napplet(options)
}
```

`ResolveNappletOptions::new` stores the callback in `fetch_blob`. Supply
a custom UTF-8 decoder with `options.with_text_decode(decode)`, where
`decode` takes `&[u8]` and returns `ResolutionResult<String>`. Both sync and
async resolution call it once after the signature, all hashes and UTF-8
have passed validation. A decoder error prevents caching and playback.
Since the shell executes `index_html()`, Kehto rejects any change to the
signed text except removing one leading byte order mark.

Treat server hints as untrusted. In `download`, restrict destinations and
redirects, set a timeout, and bound the response size. Hosts that already
use an async HTTP client can use `ResolveNappletOptions::new_async`,
`fetch_blob_async` and `resolve_napplet_async` on their own executor.
Match `NappletResolutionError.code` to distinguish invalid signatures,
malformed manifests, unavailable files and hash mismatches. Stop playback on
any resolution error.

## NIPs

Each module also exports its functions at the crate root.

| Module | What to use |
| --- | --- |
| `nip5a` | `compute_aggregate_hash` and `verify_aggregate` for path-based file sets |
| `nip5d` | `parse_napplet_manifest` for discovery, `verify_artifact` or `resolve_napplet` for playback |
| `nip51` | `parse_list` for lists and sets, `decrypt_private_items` or `decrypt_private_items_async` with a signer |
| `nip65` | `create_nip65_registry` for inbox and outbox relay lists |
| `nip66` | `create_nip66_aggregator` for relay discovery reports |
| `nip89` | `parse_handler_information`, `parse_handler_recommendation` and `build_handler_url` for app handlers |

Parsing a Nostr event only reads its fields. Use `NostrEvent::verify` to
check the event ID and signature before trusting a publisher. Playback
through the resolver performs that check automatically.

## Manifests and identity

Kehto follows [NIP-5D draft 2303](https://github.com/nostr-protocol/nips/pull/2303)
at `c56ab13d` and [NAP-INTENT](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-INTENT.md).
A named applet uses kind 35129, a publisher root uses 15129, and a snapshot
uses 5129. Use `artifact.catalog_id()` as an opaque intent catalog key. It
includes the kind and either the publisher and literal d-tag, the publisher
alone, or the snapshot event ID. Use `artifact.artifact_hash()` to identify
the particular build.

A `z` tag declares a role. An `i` tag such as
`["i", "napplet:feed/open", "filters"]` advertises an action and text
parameters. Only actions with a matching declared role enter
`manifest.archetypes`. The host chooses handlers and grants capabilities.

`artifact.bytes()` preserves every signed byte. `artifact.index_html()`
decodes UTF-8 and strips a leading byte order mark. Rust rejects malformed
UTF-8 by default. Hosts matching the Web `TextDecoder` default can call
`resolve_napplet_with_text(options, PublicationText::Utf8Replacement)` or
`resolve_napplet_async_with_text(options, PublicationText::Utf8Replacement)`.
This mode substitutes U+FFFD for malformed sequences only after every hash
passes, including on cache reads. A custom `with_text_decode` callback
requires strict mode. Choose a policy before resolving the publication.

Choose `PublicationText::Web` for readers that also require the Web resolver's
checks for current manifest text. It uses ECMAScript whitespace for the
description presence check and excludes the four ECMAScript line terminators
from named lineage identifiers. It preserves the signed strings and keeps
legacy aggregate parsing unchanged.

Add a prelude or a content security policy in the projection, after
verification. Keep the original bytes intact.

`parse_source_metadata` ignores malformed or duplicate source fields. A
Nostr repository address must identify kind 30617. Check the digest with
`verify_blob_hash` before unpacking a source archive. For screenshots and
previews, use `verify_presentation_media_bytes` and pass those same bytes
to a decoder for the returned format. Keep fallback artwork if decoding fails.

## Reusing verified bytes

Choose how much cache policy your host owns.

| Host requirement | Rust API |
| --- | --- |
| Keep files in memory | Pass `MemoryCacheStorage::default()` to `OpenNappletArtifactCacheOptions::new` |
| Keep files in a host database | Implement `CacheStorage` with `read`, `write`, `delete` and optional `estimate` |
| Choose your own freshness and eviction rules | Implement the full `NappletArtifactCache` trait and pass it to `options.with_cache(&mut cache)` |

For either storage backend, `open_napplet_artifact_cache(options)` constructs
a `CacheStorageNappletArtifactCache`. It returns `None` if storage is unavailable.
Give each profile its own namespace and one cache owner. Storage calls are
synchronous. The `now` and `on_diagnostic` fields accept host callbacks.

A shell can manage the cache through `&mut dyn NappletArtifactCache`. Use
`write_coordinate` and `get_coordinate` for refresh hints. Call
`touch_aggregate` on access, `mark_aggregate_active` on launch and
`release_aggregate_active` on close. Call `prune` to apply the byte budget.
The same trait exposes `read_blob`, `delete_blob` and
`write_verified_resolution` to the resolver.

The resolver checks the event before consulting the cache. It rehashes each
hit, deletes corrupt bytes, and saves a complete resolution only after all
files pass. Coordinate freshness defaults to 15 minutes in the foreground
and one hour in the background. A fresh coordinate can guide a refresh
decision. It never authenticates an event. Pass an explicit Unix timestamp
in milliseconds to `get_coordinate` for repeatable comparisons with web.
When omitted, the Rust cache uses its configured clock.

Active aggregates survive ordinary eviction. The hard byte limit can still
evict them. Set `on_diagnostic` to observe storage failures while network
resolution continues.

## Legacy manifests

`resolve_napplet` accepts explicit NIP-5A aggregate manifests and verifies
every file. A successful legacy load emits `KEHTO_COMPAT_LEGACY_MANIFEST`
once per process. Republish with the single-artifact schema to migrate.
Ambiguous index aliases, duplicate paths, embedded line breaks and malformed
hashes fail resolution.

Use `artifact.artifact_hash()` in new code. Calling the deprecated
`artifact.aggregate_hash()` emits `KEHTO_COMPAT_AGGREGATE_HASH` once per
process. The manifest's `aggregate_hash` field mirrors the same value for
web compatibility. Reading this plain field has no runtime hook.

## Verification

Run the tests and open the API reference from the workspace root.

```sh
cargo test -p kehto-nip
cargo doc -p kehto-nip --no-deps --open
```

Check the signed manifests, decoder inputs, cache behavior and discovery
fixtures against a built checkout of
[kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/nip).

```sh
node crates/nip/tests/manifests.mjs /path/to/kehto-web
node crates/nip/tests/auxiliary.mjs /path/to/kehto-web | cmp - crates/nip/tests/auxiliary.json
```

## License

MIT
