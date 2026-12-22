# Runtime and shell boundaries

Keep protocol state in Rust. Keep DOM and webview operations in the trusted parent. The thin interface between the two carries one prepared document, lifecycle callbacks and batches of messages.

| Decision | Owner | Value crossing the boundary |
| --- | --- | --- |
| Select the intended publication | Host | Original signed event and candidate artifact bytes |
| Check event and bytes | `kehto-nip` | `VerifiedArtifact` |
| Offer services and grant access | Host and `kehto-runtime` | Domain names, policy and verified subject |
| Prepare and track one document | `kehto-shell` | `PreparedNapplet` |
| Mount, check the exact child window and capture its port | Trusted parent module | One approved hello callback for that mount |
| Validate a message source and route the request | Bridge and runtime | NAP envelope and an internally held token |
| Execute an operation | Service and provider | Domain reply, event or cancellation |
| Deliver a batch | Bridge and parent | `FrameDelivery` routed to the original port |
| Retire the document | Both sides | Exact frame handle and close reason |

## One window can host many documents over time

Keep these identities distinct.

- A **window ID** names a host slot. A host might reuse it when a user opens another applet.
- An **instance ID** names a durable instance within the verified storage scope. Pass a stable value to `prepare_instance` if the view is recreated with a new window ID.
- A **frame ID** is a fresh Rust handle. Keep it with the trusted mount. Old callbacks use their original handle, even after the slot changes.
- A **session token** belongs to a single runtime registration. It protects callbacks that arrive after close or replacement.
- An **INC endpoint** is the public routing address another applet can use. Internal window IDs and bare d-tags are unsuitable for that purpose.

The NIP-5D ACL uses the verified d-tag and artifact hash. A scoped permission principal and the [storage namespace](../how-tos/grant-capability.md) also distinguish the signed catalog entry. Copying an old token or a user-supplied JSON identity never creates a new registration.

## A delivery can have several recipients

An in-process handler replies through `send`. A delayed handler captures a `ServiceEndpoint` before it starts work, then checks the authorization signal and the endpoint before completing it. Use `reply` for an admitted request and `push` for an eligible event. Both report a failed enqueue. The event loop drains pending deliveries and routes each by its own token.

When a user closes a tab, close its port and remove the frame. Retire its exact Rust handle even if the mount failed during preparation. When Rust initiates revocation, use the bridge's revocation callback to perform the same parent-side cleanup. Never look up a replacement solely by the old window name.

## Headless and embedded hosts

A headless test can register its own `SessionEntry` using trusted fixture inputs. A native host that runs a web napplet still needs the [web projection](../how-tos/webviews.md). It owns the navigation rules and main-frame IPC checks particular to its webview.

See [the runtime walkthrough](../tutorials/runtime-implementation.md) for a replacement test and [port debugging](../how-tos/debug-postmessage.md) for the corresponding browser checks.
