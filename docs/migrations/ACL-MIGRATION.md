# Move an access policy from `@kehto/acl` to Rust

A host that already saves `dTag:hash` entries can read its web snapshots directly.
Keep a copy of the original JSON until you have checked both allowed and denied
requests against the Rust policy. Only older stores with a publisher prefix need
a key migration.

## Match the web calls

Add `kehto-acl` to the host and import it as `kehto_acl`. Its default `json`
feature includes the snapshot readers and writer. Disable default features for
a dependency-free policy engine if another component handles persistence.

| Web | Rust | What changes |
| --- | --- | --- |
| `createState()` | `AclState::default()` | Unknown applets have access. |
| `createState('restrictive')` | `create_state(DefaultPolicy::Restrictive)` | An applet needs an explicit grant. |
| `{ dTag, hash }`, `toKey(id)` | `Identity::new(d_tag, hash)`, `to_key(&id)` | Construct the identity from verified host metadata. |
| `grant(state, id, mask)`, `revoke(state, id, mask)` | `grant(&state, &id, mask)`, `revoke(&state, &id, mask)` | Pass a `u32` mask and keep the returned snapshot. |
| `block(state, id)`, `unblock(state, id)` | `block(&state, &id)`, `unblock(&state, &id)` | A block overrides grants and keeps the stored mask. |
| `check(state, id, mask)` | `check(&state, &id, mask)` | For an existing entry, any matching bit suffices unless the entry is blocked. Check each required bit separately when all must be present. |
| `getQuota(state, id)`, `setQuota(state, id, bytes)` | `get_quota(&state, &id)`, `set_quota(&state, &id, bytes)` | The byte count is a `u64`. Keep shared values within JavaScript’s safe integer range. |
| `resolveCapabilitiesNap({ type })` | `resolve_capabilities_nap("relay.publish")` | Read `sender_cap` and `recipient_cap` as optional capability names. |
| `serialize(state)`, `deserialize(raw)` | `serialize(&state)`, `try_deserialize(raw)` | The strict reader returns a `Result`. Compare decoded entries because Rust sorts the keys. |

Use the verified artifact digest **before** injecting a bootstrap. A new build
gets a distinct ACL entry even when the name stays the same. In a running host,
`SessionEntry::identity()` combines `d_tag` and `aggregate_hash` for you.

The ACL key can coincide across publishers with the same name and bytes.
Storage and approval scopes need the verified manifest key too. Preserve that
separate input when [porting the runtime](./RUNTIME-MIGRATION.md).

## Check a sender and a recipient

A capability name such as `"relay:write"` becomes a bit through `cap_to_bit`.
The historical constants `CAP_RELAY_READ` and `CAP_RELAY_WRITE` are already
masks. An unknown name maps to zero. Reject it before calling `check`, since
an unknown identity in a permissive state passes even a zero-mask check.

```rust
use kehto_acl::{
    CAP_RELAY_READ, DefaultPolicy, Identity, cap_to_bit, check,
    create_state, grant, resolve_capabilities_nap,
};

let editor = Identity::new("editor", "ab".repeat(32));
let reader = Identity::new("reader", "cd".repeat(32));
let policy = create_state(DefaultPolicy::Restrictive);
let policy = grant(&policy, &reader, CAP_RELAY_READ);

let required = resolve_capabilities_nap("relay.publish");
let write = cap_to_bit(required.sender_cap.unwrap());
let read = cap_to_bit(required.recipient_cap.unwrap());
assert!(!check(&policy, &editor, write));
assert!(check(&policy, &reader, read));

let updated = grant(&policy, &editor, write);
assert!(check(&updated, &editor, write));
assert!(!check(&policy, &editor, write));
```

The resolver describes ACL requirements. An empty mapping cannot establish that
a message is valid or authorized. The runtime also checks the live document,
wire direction and exposed domain. For example, INC checks access when opening
a channel and checks channel membership on subsequent sends.

## Import an older snapshot once

1. Read the stored version or identify the release that wrote the data.
   An identifier such as `work:notes` makes a current `dTag:hash` key look
   like the older `pubkey:dTag:hash` format. Counting colons alone can
   silently change the owner of a grant.
2. Keep the original bytes and load them with `try_deserialize`. If it fails,
   preserve the previous policy or stop the import. To inspect an old export
   separately, `deserialize_with_report` emits one `KEHTO_ACL_WEB_RECOVERY`
   warning per affected import. A damaged record can recover as an empty
   permissive state. Never apply a recovered policy automatically.
3. For a known publisher-prefixed store, use `migrate_acl_state_with_report`
   in place of `migrateAclState`. Review merged entries before saving.
4. Save the new snapshot and its version together. Roll back by restoring the
   original snapshot and version together. A merge loses the individual
   publisher records.

This small import uses abbreviated keys to show the collision rule.

```rust
use kehto_acl::{
    KEHTO_ACL_PUBLISHER_KEYS, migrate_acl_state_with_report,
    serialize, try_deserialize,
};

let raw = r#"{
    "defaultPolicy":"restrictive",
    "entries":{
        "alice:chat:ff00":{"caps":1,"blocked":false,"quota":1024},
        "bob:chat:ff00":{"caps":2,"blocked":true,"quota":512}
    }
}"#;
let original = try_deserialize(raw).unwrap();
let mut warnings = Vec::new();
let migrated = migrate_acl_state_with_report(&original, |w| warnings.push(w));
let chat = &migrated.entries["chat:ff00"];
assert_eq!((chat.caps, chat.blocked, chat.quota), (3, true, 1024));
assert_eq!(warnings.len(), 1);
assert!(warnings[0].starts_with(KEHTO_ACL_PUBLISHER_KEYS));
assert_eq!(try_deserialize(&serialize(&migrated)).unwrap(), migrated);
```

Collisions combine the grants, retain any block and keep the largest quota.
Review historical signing bits before unblocking an imported applet. Bits 5,
6 and 7 now represent `identity:read`, `keys:bind` and `keys:forward`.
See the [compatibility register](../compatibility.md) for the diagnostic and
retirement conditions.

## Apply changes to live sessions

Use `Runtime::grant`, `Runtime::revoke`, `Runtime::block` and
`Runtime::unblock` with `&Identity` and, where needed, a capability name.
This updates the affected windows and lets the runtime retire work when
access ends. A new pure snapshot alone cannot cancel a live subscription.
Call `Runtime::persist_acl()` after the change and check its return value.
Configure `RuntimeAdapter::acl_persistence` for durable writes.

When comparing permissive defaults, the pure library seeds an entry with
the ten-bit `CAP_ALL`. The runtime uses `RUNTIME_CAP_ALL`, including newer
grants and skipping retired bit 16. Test the first mutation of an unknown
identity as well as a previously saved entry.

From the workspace root, run `cargo test -p kehto-acl` for state, snapshot
and web parity tests. In your host, revoke a grant while two windows of the
same build are open and verify both lose access. Then reopen the host and
check the persisted decision.

[ACL package](../packages/acl.md) · [Migration guides](./index.md)
