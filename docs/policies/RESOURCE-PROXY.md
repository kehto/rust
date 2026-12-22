# Resource proxy

[The pinned NAP-RESOURCE draft](https://github.com/napplet/naps/blob/ae5b9c64ab8a4d8909f288829a01e99d6bd713bc/naps/NAP-RESOURCE.md) separates resource discovery, byte requests, batches and cancellation. The Rust service accepts an injected resolver. The resolver owns the network connection and byte classification. Offer the domain only after those checks are in place.

## What the service and provider each check

| Stage | Responsibility |
| --- | --- |
| Call | Bind the request ID to a live window and verified principal. Validate the scheme, message shape and batch size. |
| Approval | Resolve the exact operation and destination. Use the provider's authorized fetch context for each outgoing request and recheck cancellation. |
| Connection | The provider must resolve DNS and validate the actual destination before connecting. Reject private, loopback, link-local, unique-local and metadata addresses. Bind the connection to the checked address. Repeat for every redirect. |
| Decode | Sniff content independently of upstream MIME claims. Apply a scheme-specific allowlist, enforce byte and decode limits, and reject active content. |
| Delivery | Keep item order, use the canonical wire encoding and suppress delayed responses after cancellation or document retirement. |

Disable automatic redirects if they prevent checking each hop. Keep the resolver separate from the host's credentialed browser session. Review [OWASP's request forgery guidance](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html) alongside the draft. A URL parser and an origin permission alone cannot check a DNS result.

## Content rules

- For Blossom use `blossom:<hash>.<extension>`. Verify the hash over the original bytes before any conversion.
- For Hashtree validate the root, nodes, chunks and decryption in the host resolver. Keep keys local. Reject a failed verification.
- Resolve a `nostr:` reference for one hop only. Keep the same network and content rules for the resolved source.
- For SVG, use an isolated, network-disabled rasterizer with explicit input, pixel and time limits. Return PNG or WebP or refuse the request. The service rejects raw SVG.
- Use the exact input URL as the lookup key within an appropriate policy and identity scope. Check current authority on a cache hit too.

## Limits and wire behavior

The reference implementation uses defaults of 10 MiB per response and 100 URLs per batch. A provider should also bound in-flight requests, redirects, retained blobs, decoded size and wall time. Charge each URL in a batch. Close streams and release any temporary handles on cancellation.

The `resource.bytesMany` request uses `urls`. Wire `blob` fields contain standard padded base64. A host byte buffer stays on the provider side of the serialization boundary. `resource.cancel` identifies the pending request by ID. There is no separate cancel error envelope. Relay sidecars require their own resource grants and checks before any prefetch.

## Test a provider

Use isolated test doubles for DNS, redirects, policy changes, a corrupt digest, oversized bytes, mislabeled MIME and cancellation during decode. Check a denied resource while the frame remains open and a completed download after the frame is gone. Keep [browser direct sources](./SHELL-RESOURCE-POLICY.md) off whenever this domain is available.
