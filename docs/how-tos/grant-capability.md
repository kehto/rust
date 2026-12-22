# Grant a capability

Choose the smallest set of operations your host needs. For a read-only theme, authorize `theme:read`. For shared or per-instance storage, use `state:read` and, if needed, `state:write`. The browser object for both storage operations is called `storage`.

## Start with explicit grants

The low-level ACL has a permissive default for web compatibility. Select `Restrictive` in a host that asks before granting access.

```rust
use kehto_runtime::{DefaultPolicy, Identity, RuntimeAdapter, create_runtime};

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..Default::default()
});
let reader = Identity::new("trail-kit", "fixture");
assert!(!runtime.check_acl(&reader, "state:read"));
assert!(runtime.grant(&reader, "state:read"));
assert!(runtime.check_acl(&reader, "state:read"));
assert!(!runtime.check_acl(&reader, "state:write"));

runtime.block(&reader);
assert!(!runtime.check_acl(&reader, "state:read"));
runtime.unblock(&reader);
assert!(runtime.check_acl(&reader, "state:read"));
assert!(runtime.revoke(&reader, "state:read"));
assert!(!runtime.check_acl(&reader, "state:read"));
```

Replace the test identity with `Identity::new(artifact.d_tag(), artifact.artifact_hash())` from [verified bytes](./verify-gateway-artifact.md). Treat a false return from `grant` or `revoke` as an unknown capability. Grant by verified build. Avoid carrying an old approval to new bytes without an explicit decision.

## Expose the corresponding domain

1. Register a service for the operation or use a built-in handler such as storage.
2. Include its bare name in the allowed domains when preparing the document.
3. With scoped permissions enabled, admit the interface for this principal and check the exact destination when a request uses a resource.
4. Check the prepared `environment.capabilities`. The applet discovers the effective surface on `window.napplet`.

The storage key includes the verified manifest identity and artifact hash. A host-supplied stable instance slot further partitions `storage.instance`. Closing a window preserves saved data. Use `cleanup_napp_state` for deliberate removal of a publication's shared and instance data. Set an appropriate byte quota with `set_state_quota`.

## Revoke and check

A block suppresses access across the build's live windows while preserving its underlying grants. Revoke a single operation to leave unrelated capabilities alone. Invalidate queued work, retire the frame when its exposed surface must change and close the port. An approved service should also stop provider-side reads promptly.

Test refusal, restore and regrant. A new approval must never revive an old subscription. For prompted decisions and independent operation budgets, use the [firewall guide](../firewall-approvals.md).

## Use your own policy outside the runtime

If your host already manages sessions and grants, use `create_nap_enforce_gate_with` to check a single capability. Resolve the window ID from a verified transport. Never let request fields select the caller.

```rust
use kehto_runtime::{Identity, NapEnforceConfig, create_nap_enforce_gate_with};
use serde_json::json;
use std::collections::BTreeMap;

let windows = BTreeMap::from([("reader", Identity::new("trail-kit", "fixture"))]);
let mut decisions = Vec::new();
{
    let mut check = create_nap_enforce_gate_with(NapEnforceConfig {
        resolve_identity_by_window_id: Box::new(|id| windows.get(id).cloned()),
        check_acl: Box::new(|_, tag, hash, capability| {
            (tag, hash, capability) == ("trail-kit", "fixture", "theme:read")
        }),
        on_acl_check: Some(Box::new(|event| decisions.push(event.decision))),
    });
    let request = json!({"type": "theme.get", "id": "t1"});
    assert!(check("reader", "theme:read", Some(&request)).allowed);
    assert!(!check("closed", "theme:read", None).allowed);
}
assert_eq!(decisions, ["allow", "deny"]);
```

The checker receives the public key, applet identifier, artifact hash and capability. NAP calls leave the public key empty. For a host that resolves by public key, use `create_enforce_gate_with` and `EnforceConfig`.

Both callback gates pass an empty identifier and hash to the checker when lookup fails, matching Kehto Web. Reject missing identities in your policy. The session-based `create_enforce_gate` and `create_nap_enforce_gate` helpers reject unregistered callers automatically.

The optional message is available to the audit callback during the check. Keep sensitive payloads out of logs. For incoming traffic, keep using `Runtime::handle_bound_message` with the current registration token so replacement documents cannot reuse an old binding.
