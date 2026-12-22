# Move from aggregate manifests to one artifact

Current NIP-5D publications name a single HTML artifact by a signed `x` digest. A legacy publication can describe a set of files and an aggregate instead. The Rust resolver can verify both formats for inspection and migration. Only the single-artifact path can prepare a web document.

## Identify the publication

| Kind | Identifier | Version check |
| --- | --- | --- |
| `5129` | Snapshot event ID | Match the exact requested event. |
| `15129` | Publisher root | Check the selected replaceable event for that publisher. |
| `35129` | Publisher and literal `d` value | Check the exact named coordinate and the selected event. |

Read `content` as a plain description. Match `z` archetypes and `i` intent declarations independently of grants. An applet can run without advertising an intent. Read all `R` and `O` declarations as bare domain names. Optional domains never become hard requirements because of a missing provider.

## Migrate stored data

1. Resolve the legacy event with the isolated NIP-5A reader. Verify the event and each declared file. Reject ambiguous index aliases and hash mismatches.
2. Have the publisher produce a self-contained HTML artifact. Compute the digest over the untouched HTML bytes and publish a new signed event using the [current schema](../reference/protocols.md). A host can inspect an old publication without access to the publisher's signer.
3. Match the requested publication and [verify the new bytes](../how-tos/verify-gateway-artifact.md). Evaluate grants and per-build data explicitly. Changing the digest changes the build identity.
4. Save the verified result. Prepare a new document for every mount, with the current policy and prelude outside the signed bytes.

Older APIs use `aggregateHash`. In current host and ACL structures the corresponding `aggregate_hash` carries the direct artifact digest. Prefer `artifact_hash()` on a resolved artifact. Keep an actual legacy aggregate distinct from the digest of its entry file.

The [compatibility register](../compatibility.md) tracks warnings and removal conditions. See the [cache guide](../how-tos/implement-napplet-artifact-cache.md) for index handling and the [conformance policy](../policies/NIP-5D-CONFORMANCE.md) for launch rules.
