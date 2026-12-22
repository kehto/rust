# kehto-acl

Kehto's access-control library tracks grants, blocks and storage quotas for each
verified applet. It also maps a wire message to the capabilities a sender and
recipient need. Each update returns a new snapshot so the host can decide when
to persist it.

## Quick start

From a Rust app with a local checkout of Kehto, add the crate by path.

```sh
cargo add --path /path/to/kehto-rust/crates/acl
```

This example grants relay reads to one build of a chat applet, then suspends
it. A real host supplies the full verified artifact hash.

```rust
use kehto_acl::{
    CAP_RELAY_READ, DefaultPolicy, Identity, block, check, create_state, grant, unblock,
};

let chat = Identity::new("chat", "ff00");
let initial = create_state(DefaultPolicy::Restrictive);
let active = grant(&initial, &chat, CAP_RELAY_READ);
let paused = block(&active, &chat);

assert!(!check(&initial, &chat, CAP_RELAY_READ));
assert!(check(&active, &chat, CAP_RELAY_READ));
assert!(!check(&paused, &chat, CAP_RELAY_READ));
assert_eq!(unblock(&paused, &chat), active);
```

## From the web API

| Web call | Rust call | Behavior |
| --- | --- | --- |
| `createState()` | `AclState::default()` | Unknown applets have access. Choose `create_state(DefaultPolicy::Restrictive)` for explicit grants. |
| `toKey(id)` | `to_key(&id)` | Produces the ACL key `dTag:hash`. Storage services enforce their own namespace rules. |
| `grant`, `revoke`, `check` | `grant`, `revoke`, `check` | Updates take a bit mask. A check succeeds if an unblocked entry holds any requested bit. |
| `setQuota`, `getQuota` | `set_quota`, `get_quota` | Quotas count bytes. The default is 512 KiB. |
| `resolveCapabilitiesNap({ type })` | `resolve_capabilities_nap("relay.publish")` | Returns `relay:write` for the sender and `relay:read` for the recipient. |
| `serialize`, `deserialize` | `serialize`, `deserialize` | The default `json` feature supports web snapshots. Rust sorts the keys and uses unsigned integer masks and quotas. |
| `migrateAclState` | `migrate_acl_state_with_report` | Imports publisher-prefixed entries and reports each migration to the host. |

The web import `@kehto/acl/capabilities` maps to
`kehto_acl::capabilities`. The crate root also re-exports those names.

The host validates the message type, direction, session and exposed domain
before applying ACL policy. A missing capability mapping grants no authority.
Use `cap_to_bit` to convert a recognized name into a mask. Reject unknown names
before calling `check`, because an unknown principal in a permissive state
passes even a zero-mask check.

`CAP_ALL` preserves the low-level web store's ten-bit default. The runtime
seeds permissive entries with `RUNTIME_CAP_ALL`, which includes newer grants
and skips retired bit 16. Historical `CAP_SIGN_*` names are deprecated. Their
bit positions now represent identity and keyboard permissions. No signing
operation is exposed.

## Save and restore

Use `try_deserialize` to reject a damaged store and keep the previous policy.
The web reader `deserialize` returns an empty permissive state for an invalid
root or null record. It skips records with malformed fields and treats array
indices as entry keys. Recovery can widen access.

For a web import, call `deserialize_with_report` with a warning callback. It
returns the same state as `deserialize` and reports `KEHTO_ACL_WEB_RECOVERY`
once per affected import. The warning contains no snapshot data. Valid imports
stay quiet. Restore a valid snapshot before applying a recovered policy.

Only run migration on a known legacy store. The old `pubkey:dTag:hash` format
is ambiguous when a current applet identifier contains a colon. An import
unions colliding grants, keeps any block and takes the largest quota.
`migrate_acl_state_with_report` emits `KEHTO_ACL_PUBLISHER_KEYS` once if it
converts any keys. Save the resulting snapshot before the next load.

## Verification

Run the tests and open the API reference from the workspace root. Disabling
default features leaves a dependency-free core suitable for WebAssembly.

```sh
cargo test -p kehto-acl
cargo test -p kehto-acl --no-default-features
cargo doc -p kehto-acl --no-deps --open
```

[The parity tests](tests/parity.rs) and [snapshot tests](tests/persistence.rs)
compare the persisted bits, message requirements and recovery behavior with
[kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/acl).
To check the fixture against a built copy of that revision, run
`node crates/acl/tests/capture-web.mjs /path/to/kehto-web`. The table includes
negative cases and web extension names. It describes host policy, independent
of which services a shell advertises.

## License

MIT
