# kehto-firewall

Kehto hosts use this crate to decide whether a napplet has approval for an
operation. A grant names a specific artifact and scope. For example, an applet
may have access to the `link` interface and still need approval to open a
particular origin.

## Quick start

Set `KEHTO_RUST` to your checkout path. From a host project, run

```sh
cargo add --path "$KEHTO_RUST/crates/firewall"
```

This example uses the verified catalog key and artifact hash from the web
test suite. In a host, take both values from your resolver after verifying
the manifest signature and the artifact bytes. The firewall checks their
shape. It cannot verify the underlying artifact.

```rust
use kehto_firewall::{
    PermissionEffect, PermissionGrant, PermissionLifetime, PermissionPolicyOptions,
    PermissionPrincipal, PermissionRequest, PermissionRequirement, PermissionRuleAction,
    create_permission_state, evaluate_permissions, put_permission_grant,
};

fn main() -> Result<(), kehto_firewall::PermissionError> {
    let request = PermissionRequest {
        principal: PermissionPrincipal::Verified {
            manifest_key: "nip5d:35129:79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798:my-napplet".into(),
            artifact_hash: "186ea5fd14e88fd1ac49351759e7ab906fa94892002b60bf7f5a428f28ca1c99".into(),
        },
        session_id: "frame:1".into(),
        request_id: "request:1".into(),
        requirements: vec![PermissionRequirement::interface("link")],
    };
    let options = PermissionPolicyOptions::default();
    let state = create_permission_state();
    let pending = evaluate_permissions(&state, &request, &options)?;
    assert_eq!(pending.decision, PermissionRuleAction::Ask);

    // After the user approves interface access for this session
    let grant = PermissionGrant {
        id: "interface".into(),
        principal: request.principal.clone(),
        permission: pending.missing[0].clone(),
        effect: PermissionEffect::Allow,
        lifetime: PermissionLifetime::Session,
        session_id: Some(request.session_id.clone()),
        request_id: None,
    };
    let approved = put_permission_grant(&state, &grant, &options)?;
    let decision = evaluate_permissions(&approved, &request, &options)?;
    assert_eq!(decision.decision, PermissionRuleAction::Allow);
    Ok(())
}
```

## From the web API

| Web call | Rust call | Host responsibility |
| --- | --- | --- |
| `permissionPrincipalKey` | `permission_principal_key` | Bind verified manifest and artifact values to the current endpoint. |
| `evaluatePermissions` | `evaluate_permissions` | Supply every resource, network or registered extension requirement. Each domain also needs interface access. |
| `putPermissionGrant` | `put_permission_grant` | Use a unique ID. Reusing an ID replaces the old decision. |
| `admitPermissionGrants` | `admit_permission_grants` | Admit one napplet's batch, pin any grants it relies on and handle displaced sessions. |
| `consumePermissionGrants` | `consume_permission_grants` | Recheck and atomically install the returned state before executing an allowed operation. |
| `revokePermissionGrant` | `revoke_permission_grant` | Cancel pending work and live delivery that relied on the grant. |
| `createPermissionRules` | `create_permission_rules` or `PermissionRules::from_scopes` | Start with `Ask` or supply global and per-napplet preferences. |

The Rust calls borrow their inputs. Pass `&PermissionPolicyOptions::default()`
where the web call omits options. Functions that validate input return
`Result`. A matching denial is a successful decision with action `Deny`.
An explicit denial wins even when a matching allow exists.

## Scope and lifetime

- Exact keys preserve resource identity. Keep secrets out of keys and prompts.
- Directory grants match whole virtual path segments. The filesystem service
  must still authorize resolved aliases, mounts and individual mutations.
- Origin grants match a normalized HTTP or WebSocket origin. ICE grants match
  one STUN or TURN endpoint, including its port and optional transport.
- Register extension names such as `extension:payment` in the policy options.
  The corresponding Rust category is `PermissionCategory::Extension("payment".into())`.

Persistent grants require a verified principal. Development targets can use
session and once grants. A session binds one endpoint generation. A once grant
also binds a fresh host-generated request token. Never reuse a wire request ID
as that token. `consume_permission_grants` leaves a once grant intact when
another requirement needs approval or denies the operation.

## Defaults, limits and storage

Use `resolve_permission_rule` on uncovered requirements. It checks operation,
domain and default in that order, first for this napplet and then globally.
Interface access skips operation rules. The runtime checks a default allow
on each request without creating a grant. Per-napplet preferences follow the
manifest across updates. Grants remain specific to the approved artifact.

`permission_limits` defaults to 128 submitted requirements and 2,048 grants,
with a share of 512 per napplet across versions. The ceilings are 1,024 and
16,384 respectively. As in the web implementation, the request check precedes
implicit interface expansion. Include each interface explicitly when planning
a total budget. Fair admission evicts only unpinned session grants, oldest
first, starting with the requesting napplet when it exceeds its share and
then the largest eligible holder.

`serialize_permissions` writes persistent grants only. Restore them with
`deserialize_permissions`. Store standing rules separately with
`serialize_permission_rules` and `deserialize_permission_rules`. The loaders
check complete version 1 documents, up to 2,097,152 UTF-16 code units for
grants and 524,288 for rules. A failed load returns an error. Keep your
previous validated policy or require fresh approval.

The runtime owns prompts, delivery and cancellation. The ACL and any
host-installed rate limiter continue to apply independently.

## Verify the port

Run `cargo test -p kehto-firewall` from the workspace. The fixtures include
decisions, normalized origins, evictions and serialized documents from
[Kehto web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/firewall).
Set `KEHTO_WEB` to that built checkout to compare its results with the
checked-in vectors.

```sh
node crates/firewall/tests/web-vectors.mjs "$KEHTO_WEB" | cmp - crates/firewall/tests/web-vectors.json
cargo doc -p kehto-firewall --no-deps --open
```
