# Architecture

A Kehto host makes three decisions for each applet. Which bytes should run? Which operations can this document perform? Which provider will perform each operation? Each decision has its own entry point.

```text
Signed event and candidate bytes
           │
      kehto-nip ──────── verified artifact
                               │
Trusted parent ◀───────── kehto-shell ─────────────── host UI
     │                         │                      kehto-wm (optional)
     │ private port            │ bound session
     ▼                         ▼
Sandboxed iframe         kehto-runtime ────────────── kehto-acl
window.napplet.*               │                  ┌── kehto-firewall
                               │                  └── kehto-rate-limit
                               ▼
                       ServiceHandler
                         ├─ your implementation
                         ├─ kehto-services + providers
                         └─ kehto-mocks + controls
```

The diagram shows responsibilities. To see the exact Cargo dependencies of a component, run `cargo tree -p kehto-shell --edges normal --depth 1` or browse the [package guide](../packages/index.md).

## Verification comes first

An applet publisher signs a manifest that names the digest of a single HTML artifact. A host obtains the event from a relay or another source. It checks which event it wanted, verifies the signature and checks the downloaded bytes against the digest. The [NIP crate](../packages/nip.md) returns a `VerifiedArtifact`. A malicious gateway can withhold the bytes. It cannot substitute its own HTML while keeping that digest valid.

The [shell](../packages/shell.md) prepares a copy containing browser policy and the bootstrap. The signed artifact stays unchanged. One frame gets a fresh identity handle for one document. The trusted parent uses the bundled module to mount the copy and bind its first valid channel.

## Admission and dispatch

The host sets an upper bound on the injected domains. The runtime can evaluate [scoped permissions](../firewall-approvals.md) before launch and before an operation touches a resource. A domain can exist even when a particular operation will be denied.

For example, the presence of `window.napplet.relay` lets an applet issue a request. A subscription still needs the applicable ACL grant. An explicit relay hint selects that destination directly. The host checks any network approval against the selected endpoint before it connects. Subscriptions close on revocation and pending results cannot move to another document.

[The runtime](../packages/runtime.md) owns sessions and routes the envelope. A [service](../packages/services.md) validates its domain's fields and uses a host-supplied provider. For tests, a [mock](../packages/mocks.md) occupies the same service slot. The reference services and mocks can coexist in one host.

## Independent choices

- **Native view.** The host creates the view and chooses its IPC transport. The [trusted parent](../how-tos/webviews.md) is the browser side of that transport.
- **Window policy.** Use [kehto-wm](../packages/wm.md) to track focus and layout, or map your existing windows to stable slots.
- **Work placement.** Execute inline or [move a service or runtime to a worker](../how-tos/worker-placement.md). Keep UI handles on the thread that owns them.
- **Provider policy.** Supply the signer, relay pool, device picker, persistence and approval UI. A provider receives the admitted operation and only the data it needs.
- **Verification tools.** Run [conformance](../packages/conformance.md) against a target. Use [web comparisons](../parity.md) to check whether a port changed observable behavior.

## A useful first cut

Start with the [runtime tutorial](../tutorials/runtime-implementation.md) to test your handler. Once the service behaves as expected, add [a shell around it](../tutorials/minimal-host-shell.md). The applet keeps using the same domain and message types through either arrangement.
