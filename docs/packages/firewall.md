# Scoped permissions

Use `kehto-firewall` to evaluate an operation for a verified principal at a particular scope. The library stores decisions as data. The runtime handles prompts, sessions and cancellation.

| Package | `kehto-firewall` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/firewall`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/firewall) |
| Reference | [Rust API](/api/kehto_firewall/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/firewall) |

## Model a request

Identify the principal by the signed catalog key and the verified build hash. A development target has its own identity and a narrower lifetime. Build the requirements from the actual operation after resolving user and provider choices.

- `PermissionRequirement::interface("link")` asks for access to an interface.
- A resource requirement can cover an exact key or a virtual directory.
- A network requirement can name the exact HTTP, WebSocket or ICE destination.
- A registered extension can define its own exact resource category.

Normalize inputs at the policy boundary. Keep independent destinations separate, including the individual relays selected by a planner. An interface grant on its own cannot authorize the destination.

## Evaluate and consume

| Web call | Rust entry point | Role |
| --- | --- | --- |
| `createPermissionState` | `create_permission_state` | Start an empty grant set |
| `evaluatePermissions` | `evaluate_permissions` | Inspect coverage and missing authority |
| `admitPermissionGrants` | `admit_permission_grants` | Check candidate grants and capacity together |
| `consumePermissionGrants` | `consume_permission_grants` | Spend the applicable single-use decisions |
| `resolvePermissionRule` | `resolve_permission_rule` | Apply host rules to a subject |

Persist durable rules and grants separately. Bind a one-use grant to the operation, and a session grant to a fresh registration. Closing a window invalidates its outstanding waits. The [approval walkthrough](../firewall-approvals.md) shows how the host supplies UI and drives delayed decisions.

Use [ACL](./acl.md) for coarse capabilities and [rate limits](./rate-limit.md) for timing. Passing either check alone is insufficient to admit a scoped operation.
