# Verify a gateway artifact

A gateway can return useful bytes. The event and the digest it signs determine whether those bytes belong to the requested publication.

## Check the event and the bytes

First match the expected event ID or [coordinate](../concepts/gateway-artifacts.md). For named publications, compare the publisher and exact `d` value too. Keep HTTP response bytes unmodified.

This example reads the signed Trail kit fixture from the directory passed to it. Run the demonstration in the manual's `tests/docs` package with `cargo test --locked --doc -p kehto-doc-tests`. The last assertion checks that appending one space invalidates the artifact.

```rust
use kehto_nip::{NostrEvent, VerifiedArtifact, verify_artifact};
use std::path::Path;

fn verified(dir: &Path) -> Result<VerifiedArtifact, Box<dyn std::error::Error>> {
    let json = std::fs::read(dir.join("manifest.json"))?;
    let event: NostrEvent = serde_json::from_slice(&json)?;
    let bytes = std::fs::read(dir.join("index.html"))?;
    Ok(verify_artifact(&event, &bytes)?)
}

let applet = verified(Path::new("../../examples/host-shell/applet")).unwrap();
assert_eq!(applet.d_tag(), "trail-kit");
let mut changed = applet.bytes().to_vec();
changed.push(b' ');
assert!(verify_artifact(applet.event(), &changed).is_err());
```

For a network gateway use the same `verify_artifact(&event, &bytes)` call. Interpret the resulting `NappletResolutionError` before deciding whether another candidate can help. A new copy of the HTML cannot repair a bad signature.

## Fetch by digest instead

Supply a downloader to fetch a candidate for each publisher hint. The host enforces redirect, destination, credentials, response size and timeout policy before it hands back bytes. Reject disallowed redirects at every hop. Download into a bounded buffer.

```rust
use kehto_nip::{
    NostrEvent, ResolutionResult, ResolveNappletOptions, VerifiedArtifact,
    fetch_blob, resolve_napplet,
};

fn fetch(
    event: &NostrEvent,
    mut download: impl FnMut(&str) -> std::io::Result<Vec<u8>>,
) -> ResolutionResult<VerifiedArtifact> {
    let options = ResolveNappletOptions::new(event, |hash, servers| {
        fetch_blob(servers, hash, &mut download)
    });
    resolve_napplet(options)
}
```

For an asynchronous client, use `ResolveNappletOptions::new_async` with `fetch_blob_async` and `resolve_napplet_async` on your executor. Keep a waiter scoped to the requested slot. Drop its result if the user moved on.

## Mount exactly once

Give the verified artifact to [the bridge](./webviews.md). It checks the current format and prepares a fresh copy. A network URL or already-bootstrapped gateway document is unsuitable as the frame source. Read [NIP-5D event migration](../migrations/NIP-5D-EVENT-SCHEMA.md) before importing older aggregate records.
