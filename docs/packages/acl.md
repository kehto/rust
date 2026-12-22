# Access control

Use `kehto-acl` to decide which actions a verified build may perform. It also tracks blocks, quotas and the capabilities needed to receive a message. The crate returns updated snapshots. The host chooses how and when to save them.

| Package | `kehto-acl` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/acl`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/acl) |
| Reference | [Rust API](/api/kehto_acl/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/acl) |

## Start from a policy

```rust
use kehto_acl::{
    CAP_RELAY_READ, DefaultPolicy, Identity, check, create_state, grant,
    resolve_capabilities_nap,
};

let applet = Identity::new("reader", "fixture");
let empty = create_state(DefaultPolicy::Restrictive);
let saved = grant(&empty, &applet, CAP_RELAY_READ);
assert!(check(&saved, &applet, CAP_RELAY_READ));
assert!(!check(&empty, &applet, CAP_RELAY_READ));
let caps = resolve_capabilities_nap("relay.publish");
assert_eq!(caps.sender_cap, Some("relay:write"));
assert_eq!(caps.recipient_cap, Some("relay:read"));
```

An ACL key uses the d-tag and verified artifact hash. The runtime converts capability names into bits and rejects unrecognized names. A permissive default allows unknown identities. A block supersedes individual grants and lifting it restores the prior state.

## Choose a layer

| Need | Entry point |
| --- | --- |
| Pure update or test | `create_state`, `grant`, `revoke`, `check`, `block` and `unblock` |
| Inspect the message mapping | `resolve_capabilities_nap`, `cap_to_bit` and `bits_to_capabilities` |
| Set the storage allowance | `set_quota` and `get_quota`, in bytes |
| Restore a trusted saved snapshot | `try_deserialize` with the default `json` feature |
| Inspect a damaged Web export | `deserialize_with_report` and a host diagnostic sink. Review the result before granting access. |
| Update live windows | [Runtime](./runtime.md) grant, block and revoke methods |

The low-level `CAP_ALL` preserves an older mask. The runtime uses `RUNTIME_CAP_ALL` when seeding permissive entries. Keep capability checks and route validation separate. A missing mapping cannot establish that an envelope is a valid request.

Disable default features for the dependency-free policy core. The [ACL migration guide](../migrations/ACL-MIGRATION.md) covers stored keys and the [grant guide](../how-tos/grant-capability.md) covers a live host.
