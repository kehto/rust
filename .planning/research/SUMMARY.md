# Port boundaries

The web toolkit at cce65053 has eleven packages besides Paja. Its runtime creates a session registry, access gates, an event buffer and domain handlers. Shell owns the iframe and transport. Services run behind registered handlers. The Rust host can preserve that split with a synchronous state machine and host callbacks for I/O. Browser APIs still require a small JavaScript component. The web applet never receives native IPC authority.

NAP-SHELL is optional. NIP-5D PR 2303 at c56ab13d448b9995db58885813e9901569a96218 requires the private MessagePort to come from the verified child. The first handoff binds identity. Loading or messaging again retires it. Test replacement, blocked grants, stale replies and signed-byte provenance across the Rust and browser boundary.

Compare source behavior with the upstream contracts. The registry at napplet/naps 005a70f includes five merged domains. Draft heads are pinned individually. NAP-WORKER PR 107 advanced to 597ce99 after the cached registry. Opaque workers require a separate policy grant.
