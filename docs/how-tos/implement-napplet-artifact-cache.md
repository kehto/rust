# Cache verified bytes

Open a cache once per profile and pass it to the resolver on each launch. This walkthrough loads Trail kit twice with a counting downloader. The second verification reuses the first blob.

```rust
use kehto_nip::{
    MemoryCacheStorage, NostrEvent, OpenNappletArtifactCacheOptions,
    ResolveNappletOptions, open_napplet_artifact_cache, resolve_napplet,
};
use std::{fs, path::Path};

let dir = Path::new("../../examples/host-shell/applet");
let event: NostrEvent = serde_json::from_slice(
    &fs::read(dir.join("manifest.json")).unwrap()
).unwrap();
let bytes = fs::read(dir.join("index.html")).unwrap();
let options = OpenNappletArtifactCacheOptions::new(MemoryCacheStorage::default());
let mut cache = open_napplet_artifact_cache(options).unwrap();
let mut downloads = 0;

for _ in 0..2 {
    let options = ResolveNappletOptions::new(&event, |_, _| {
        downloads += 1;
        Ok(bytes.clone())
    }).with_cache(&mut cache);
    let artifact = resolve_napplet(options).unwrap();
    assert_eq!(artifact.bytes(), bytes);
}
assert_eq!(downloads, 1);
```

The path is relative to the manual test crate in `tests/docs`. A production loader obtains the event from your discovery layer and replaces the closure with [a bounded fetch](./verify-gateway-artifact.md).

## Persist across launches

1. Implement `CacheStorage` for a backend that can open, read, write and delete entries. Use a private namespace per user profile. Configure a storage estimate if you have one.
2. Construct `OpenNappletArtifactCacheOptions::new(storage)`. Set the byte ceilings, clock and `on_diagnostic` callback. Keep credentials and artifact contents out of logs.
3. Handle `None` from `open_napplet_artifact_cache` by resolving without a cache. Keep one owner of a given index. Run blocking storage calls away from your UI thread.
4. Call `mark_aggregate_active` with the verified d-tag and hash while a view is open. If several views share the same build, track your view count and call `release_aggregate_active` on the last close.
5. For a different eviction strategy, implement `NappletArtifactCache` directly. A cache entry always returns to the verifier before execution.

## Test recovery

Alter a cached blob and reload. The resolver should discard it and try the downloader. Repeat with a backend that rejects writes. A successful verification still returns the applet. Test a new signed publication at the same coordinate, two publications sharing bytes and a hard-limit eviction while a previous version is running.

See [cache strategy](../concepts/napplet-web-cache-strategy.md) for quotas, pinning and refresh intervals.
