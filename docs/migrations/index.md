# Move a host from Kehto Web

Port the host one boundary at a time. Keep a working web run and the exact same signed applet as a comparison. The applet continues to call its injected API. Most host factories keep the same words in Rust's `snake_case` spelling.

Use the [Web to Rust lookup](../reference/lookup.md) to search either spelling, compare the arguments and jump to the Rust declaration.

| Start with | What to keep | What to change |
| --- | --- | --- |
| [Publication schema](./NIP-5D-EVENT-SCHEMA.md) | Signed event, exact bytes and expected identity | Carry a `VerifiedArtifact` up to the projection |
| [ACL and saved state](./ACL-MIGRATION.md) | Grant meaning, bit positions and explicit policy | Validate the old snapshot before replacing the active one |
| [Runtime](./RUNTIME-MIGRATION.md) | Source binding, domain names, actions and result IDs | Keep a registration token and drain delivery batches |
| [Service handlers](./SERVICES-MIGRATION.md) | Provider responsibilities and operation order | Use traits, owned request values and explicit cancellation |
| [Shell](./SHELL-MIGRATION.md) | Sandboxed iframe, prelude and single transferred port | Retain the frame handle in Rust and choose a trusted parent transport |

## Start with one operation

Open Trail kit in [the example shell](../tutorials/minimal-host-shell.md). Capture `theme.get` and its result, then change the palette. Compare field names, result order and the destination document. Withhold `storage` and repeat. Next, retire the frame during a pending operation. An incoming reply must still be associated with the retired document.

Keep this small trace while moving the rest of the providers. The [parity guide](../parity.md) shows how to refresh the upstream fixtures and find signatures that changed shape. Some TypeScript callbacks become Rust trait methods. Browser-only utilities remain callable from the trusted parent.

## Review old behavior explicitly

Use the [compatibility register](../compatibility.md) to decide which persisted data needs an import and which old forms should be rejected. Check each [contract revision](../reference/protocols.md) before treating a web fixture as normative. There is no Paja migration in this release.
