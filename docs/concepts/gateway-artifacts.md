# Gateway artifacts

A gateway can reduce startup time by returning an event and its HTML together. A host can also obtain the two from separate places. In both paths, keep the requested publication, the event and the response bytes separate until verification finishes.

## Which event did the user request?

| Input | Check before accepting the event |
| --- | --- |
| A snapshot | Match the requested event ID and kind `5129`. |
| A publisher root | Match the publisher and kind `15129`. |
| A named publication | Match the publisher, kind `35129` and literal `d` value. |

The resolver checks a supplied event. Your discovery layer decides which event satisfies the user's request and handles freshness for replaceable publications. A different publisher can produce a perfectly valid signature over different content.

## Which bytes may run?

A current publication carries one `x` tag with the artifact digest. Signature verification authenticates the event and the digest it contains. The resolver computes the digest over the response bytes **before** interpreting HTML, decoding a byte order mark or inserting a bootstrap.

Pass those bytes to [`verify_artifact`](../how-tos/verify-gateway-artifact.md). A redirect, MIME type, cache key, unsigned digest header or gateway-provided display name cannot substitute for either check. Keep relay and gateway errors separate from a signature failure in your UI.

## What belongs in the cache?

Store the original bytes and the verified event reference. The projection is specific to one document. It can include grants, resource policy and a version of the binding that changes independently of the artifact. Reusing an old `srcdoc` can replay an obsolete decision.

Read [cache strategy](./napplet-web-cache-strategy.md) and [the NIP-5D policy](../policies/NIP-5D-CONFORMANCE.md) before adding a persistent backend.
