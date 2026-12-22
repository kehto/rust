# Scoped firewall approvals

A reader asks for the `relay` interface at launch. Later it wants to connect to `wss://relay.example/feed`. Those are two decisions. The first determines whether the applet can see `relay`. The second determines which destination the host can contact for a particular request.

Use this guide if you own the host. A napplet discovers the interfaces its host injected and handles each domain's response. It never issues its own approval tickets.

## Choose where to apply policy

| Layer | Responsibility |
| --- | --- |
| [`kehto-firewall`](./packages/firewall.md) | Normalize a requirement, evaluate a grant snapshot, resolve a standing rule or calculate a replacement snapshot. These functions take their inputs explicitly and perform no I/O. |
| [`kehto-runtime`](./packages/runtime.md) | Bind a verified identity to a live registration. Queue prompts, recheck answers, consume one-use decisions and cancel work when authority changes. |
| [`kehto-acl`](./packages/acl.md) | Check identity blocks and named sender or recipient capabilities. A scoped approval cannot override them. |
| [`kehto-rate-limit`](./packages/rate-limit.md) | Apply optional budgets to operations and prompts independently. Passing a budget grants no permission. |
| [`kehto-shell`](./packages/shell.md) and the host | Verify the document, choose available domains, show trusted UI and inject only the admitted interfaces. The host supplies durable storage and schedules timer checks. |
| [Services](./packages/services.md) | Validate the actual request, plan destinations, check cancellation before side effects and return the response defined by the domain. |

Set `RuntimeAdapter.permissions` to opt in. If you omit it, the runtime has no scoped approval manager. Existing ACL entries, old firewall settings and relay preferences never become scoped grants.

## Configure a host

This host starts with a restrictive ACL. It installs independent operation and prompt budgets. It can drive prompts through the event loop. Synchronous calls that still need a user decision will fail until the host supplies a prompt callback.

```rust
use kehto_rate_limit::{
    create_rate_limiter, default_prompt_rate_limit_config, default_rate_limit_config,
};
use kehto_runtime::{
    DefaultPolicy, PermissionAdapter, Runtime, RuntimeAdapter, RuntimePermissions,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let operations = create_rate_limiter(default_rate_limit_config())?;
    let prompts = create_rate_limiter(default_prompt_rate_limit_config())?;
    let permissions = RuntimePermissions::new(PermissionAdapter {
        rate_limiter: Some(Box::new(operations)),
        prompt_rate_limiter: Some(Box::new(prompts)),
        max_pending: 32,
        timeout_ms: 30_000,
        ..Default::default()
    })?;
    let runtime = Runtime::new(RuntimeAdapter {
        acl_default_policy: DefaultPolicy::Restrictive,
        permissions: Some(permissions),
        ..Default::default()
    });
    assert!(runtime.has_permissions());
    Ok(())
}
```

Grant the [ACL capabilities](./how-tos/grant-capability.md) the host is prepared to support. Supply `RuntimeAdapter.get_focus_context` to sample host focus at each budget check, including the first launch prompt and delayed service calls. Without a provider, use `RuntimePermissions::set_focused` when focus changes. A new registration starts focused. The default clock measures elapsed milliseconds. Platforms without a native monotonic clock can supply `PermissionAdapter.now`.

The default queue holds 64 pending decisions. The default deadline is 60 seconds, including time spent waiting for an equivalent prompt. The example shortens both limits. A running operation leaves the queue and follows its domain's execution deadline.

Neither rate limiter is installed by default. The prompt preset permits 12 prompts per minute and a burst of eight in the first three seconds of one registration. A standing rule or an existing grant that covers the request costs no prompt token. Startup admission spends no operation tokens. The operation preset flags sustained excess and blocks excessive startup bursts. See [rate limits](./packages/rate-limit.md) for focus and refill behavior.

### Choose a principal

Use the verified manifest key and digest of the original artifact, before injecting a prelude or rewriting the HTML. A `d` tag and digest identify the ACL record. The permission principal also needs the verified catalog key. Never accept these values from an applet message.

For unsigned development builds use `PermissionPrincipal::Development { target, artifact_hash }` with the host's exact target and the digest it computed. Development decisions last at most one registration. A new navigation gets a fresh registration even if the host reuses the same window ID.

## Admit the document before executing it

Copy the manifest's `requires` into `PermissionAdmissionRequest.required`, include `optional` and pass the host's actual `available` list. Unsupported required domains fail immediately. Kehto asks about the required interfaces and any non-interface `launch_requirements` together, then considers each available optional interface separately. Refusing an optional interface leaves it out. Cancelling a prompt cancels the launch.

For a synchronous host, supply `PermissionAdapter.prompt` and call `Runtime::prepare_admission_for`. The runtime releases its shared policy lock during the callback. Other windows can use existing decisions. A second request that needs the same synchronous dialog returns `Busy`. Keep the callback short because it still occupies the calling thread. An uncovered synchronous request without a prompt callback returns `Unavailable`.

For a native dialog, start an admission and return control to the event loop. This example uses fixture values in place of a verified catalog record and simulates one user choice. It never loads an iframe.

```rust
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, PermissionAdapter, PermissionAdmissionRequest,
    PermissionLifetime, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(PermissionAdapter::default())?),
        ..Default::default()
    });
    let entry = SessionEntry::new("reader", "feed", "a".repeat(64))
        .with_manifest_key(format!("nip5d:35129:{}:feed", "b".repeat(64)));
    let request = PermissionAdmissionRequest {
        available: vec!["relay".into(), "theme".into()],
        required: vec!["relay".into()],
        ..Default::default()
    };
    let step = runtime.begin_document_admission(
        &entry.window_id,
        &entry.identity(),
        entry.permission_principal.clone().unwrap(),
        &request,
    );
    let Some(AdmissionProgress::Prompt { ticket, prompt }) = step else {
        panic!("this fixture has one unanswered requirement")
    };
    assert_eq!(prompt.missing[0].domain, "relay");

    // The host can keep the ticket while the dialog is open.
    let answer = ApprovalAnswer::Allow(PermissionLifetime::Session);
    let next = runtime.answer_document_admission(ticket, answer);
    let Some(AdmissionProgress::Complete(admission)) = next else {
        panic!("this fixture has no optional interfaces")
    };
    assert!(admission.is_admitted());
    assert_eq!(admission.domains, ["relay"]);
    let entry = entry.with_domains(admission.domains.clone());
    let token = runtime.register_admitted_session(entry, &admission).unwrap();
    assert!(runtime.is_current(&token));
    runtime.destroy_bound_window(&token);
    Ok(())
}
```

Real dialogs must handle each step, including the first one.

| Result | Host action |
| --- | --- |
| `Some(AdmissionProgress::Prompt { ticket, prompt })` | Display the trusted principal, `prompt.missing` and `prompt.allow_lifetimes`. Keep the ticket in host memory. Return the user's answer with `answer_document_admission`. |
| `Some(AdmissionProgress::Waiting(ticket))` | Another equivalent request owns the prompt. After it settles, call `poll_document_admission(ticket)`. |
| `Some(AdmissionProgress::Complete(result))` | Proceed only if `result.is_admitted()`. Otherwise show the status and any `denied_required` domains. |
| `None` | Stop. The runtime, identity or ticket could not authorize that launch. |

After a delay, call `Runtime::check_admission` immediately before injecting bytes. Proceed only on `Ok(true)`. Retry `Busy` after the current policy update finishes. Keep the original result for `register_admitted_session`. Its private proof survives a Rust clone. Serialized output and an edited domain list cannot grant access. If preparation stops after approval, call `Runtime::cancel_admission` with that result.

The [browser bridge](./how-tos/webviews.md) supports both `begin_browser_admission` for a deferred decision and `admit_browser_document` for a synchronous one. Its optional `shell` environment can report readiness independently of app permissions. A `shell.ready` message never authenticates the document.

The bridge asks separately for each browser source directive and origin. A direct browser source excludes the mediated `resource` interface. The bridge rejects a document that requires `resource` in this mode and omits the interface when optional. Browser CSP scheme matching still applies. Direct requests bypass service budgets, so retire the frame when that authority changes. See the [shell resource policy](./policies/SHELL-RESOURCE-POLICY.md).

## Approve one operation

Capture the exact request before asking. For a registered service, use `ServiceRuntimeContext::authorize_operation` for synchronous work or `authorize_with_signal` for work that may finish later. Capture a `ServiceEndpoint` for the original registration. Check the returned signal before each delayed side effect and use the endpoint for replies.

A host driving an operation itself can use the lower-level queue below. The host is responsible for checking the source, domain exposure and ACL when it calls `RuntimePermissions` directly. The example plans two relay paths, makes no connections and advances a test clock to expire a second prompt.

```rust
use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, ApprovalProgress, PermissionAdapter, PermissionLifetime,
    PermissionPrincipal, RelayOperationPlan, RuntimePermissions, relay_requirements,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(AtomicU64::new(0));
    let now = clock.clone();
    let mut manager = RuntimePermissions::new(PermissionAdapter {
        now: Box::new(move || now.load(Ordering::Acquire)),
        timeout_ms: 5_000,
        ..Default::default()
    })?;
    let hash = "a".repeat(64);
    let principal = PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: hash.clone(),
    };
    manager.register("reader", principal, &hash)?;
    let plan = RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: vec![
            "wss://relay.example/feed".into(),
            "wss://relay.example/archive".into(),
        ],
        local_only: false,
    };
    let scopes = relay_requirements(&plan)?;
    assert_eq!(scopes.len(), 2); // One interface and one distinct origin.
    let first = manager.begin_approval("reader", "relay.subscribe", &scopes)?;
    let ApprovalProgress::Prompt(_) = manager.poll_approval(&first)? else {
        panic!("expected a prompt")
    };
    let once = ApprovalAnswer::Allow(PermissionLifetime::Once);
    let signal = manager.answer_approval(&first, once)?;
    signal.check()?;
    assert!(manager.grants().is_empty());

    let second = manager.begin_approval("reader", "relay.subscribe", &scopes)?;
    let ApprovalProgress::Prompt(prompt) = manager.poll_approval(&second)? else {
        panic!("one-use approval cannot cover another request")
    };
    let closed = prompt.signal.listen();
    let worker = std::thread::spawn(move || {
        closed.wait_timeout(std::time::Duration::from_secs(5))
    });
    clock.store(5_000, Ordering::Release);
    manager.expire_pending();
    worker.join().expect("dialog worker failed")?;
    assert!(prompt.signal.aborted());
    assert!(matches!(
        manager.answer_approval(&second, once),
        Err(ApprovalFailure::Cancelled)
    ));
    assert!(!signal.aborted());
    first.cancel();
    assert!(signal.aborted());
    Ok(())
}
```

Run `runtime.with_permissions(RuntimePermissions::expire_pending)` from a host timer so idle prompts close on time. Every begin, poll and answer also checks the deadline. Close the dialog when `prompt.signal.aborted()` becomes true. To abandon a pending document, call `ticket.cancel()` and then `runtime.poll_document_admission(ticket)`. A late answer cannot install a grant.

### Wake a worker on cancellation

Call `signal.listen()` before handing a request to a worker. Each `ApprovalListener` receives one notification when the request is cancelled, its authority is withdrawn or its service detaches. A listener created after cancellation receives it immediately. Dropping the listener unsubscribes it. Other listeners and the operation continue independently.

Use `wait()` or `wait_timeout(duration)` on a worker thread. Release locks the cancelling code might need before waiting. A timeout leaves the listener active. On an event loop, use `try_wait()` or have the worker post a message to the UI. The listener uses a channel, so it never calls your UI from the cancelling thread. The channel disconnects after delivery or when all cancellation sources disappear.

If cancellation wakes a synchronous prompt, discard the answer. Kehto reports `Cancelled` even if the cancelling thread still holds the policy lock.

For a mounted frame, `Runtime::is_live` lets the host keep the frame during brief policy contention. Require `runtime.is_current(&delivery.token)` and `!delivery.is_revoked()` before sending a queued result. A later grant cannot revive a revoked result. If you encode the payload in advance, keep its `delivery.lease()` for this check.

An operation from a detached service cannot spend the replacement’s budget. Kehto checks the service registration before charging an operation and again before opening a dialog. A prompt already on screen shares the same cancellation signal.

The synchronous convenience calls are `RuntimePermissions::authorize` and `run`. Standard service dispatch uses synchronous authorization. Starting a deferred operation yourself does not suspend or resume an unrelated service call. Release the manager lock before waiting on UI, a signer or a transport. Cancellation stops future work. It cannot undo bytes already sent.

### Plan destinations before asking

The runtime binds each relay plan to the document that requested it. If you drive `RelayHandler` directly with a separate planner, call `begin_relay_plan_with_permissions` before starting the worker. Pass the same manager to `complete_relay_plan` and `poll_with_permissions`. Use `begin_relay_plan` only for unscoped dispatch.

Closing the document drops the old plan and any late reply. If you revoke access and grant it again while the planner is running, the applet must submit a new request. A busy manager pauses polling until the next turn. The original 15-second deadline still applies.

- **Relay and outbox.** A hint chooses a destination. Authorize each distinct WebSocket origin, keep the exact approved URLs in the plan and reject incomplete required fanout. Recheck cancellation after signing. Relay authentication requires its own signing policy. The `relay.query.relay` hint is a [Kehto extension](./compatibility.md).
- **Links.** Validate the URL and scheme before requesting an exact `link.open` resource. An interface grant alone cannot open a URL. The host opener must isolate the destination from the applet.
- **Resources.** Authorize the requested resource and each actual HTTP or HTTPS origin, including redirect hops. Recheck cancellation before connection and while reading. Apply [transport and proxy policy](./policies/RESOURCE-PROXY.md) independently of origin matching.
- **Extensions.** Register exact message names and capabilities. With scoped permissions, the runtime bounds a JSON snapshot to 8,192 values, 32 levels and 1,048,576 UTF-16 code units in strings and keys. It accepts at most 4,096 distinct `(type, id)` pairs per registration. Services supply their own `on_permission_denied` response and request any additional resource or network scopes.

Storage, INC and CONFIG also use the operation budget. Cleanup remains available when the budget is exhausted. An open INC channel already has authorization, so emitting and broadcasting on it spend no further tokens. The runtime observes the budget for channel listing, CONFIG snapshots, subscriptions and schema registration because those contracts lack a budget rejection response. See the [checked protocol revisions](./reference/protocols.md).

## Keep decisions current

| Lifetime | Applies to |
| --- | --- |
| `Once` | One captured operation. A second request waits for its own answer. Startup accepts a once-only refusal, but requires a longer-lived approval. |
| `Session` | A single registration. Navigating away or closing the window retires it. |
| `Persistent` | A verified principal and the exact approved artifact. Requires successful durable storage. |

Stored denials take precedence. `PermissionAdapter.default_decision` receives the request and its uncovered scopes before Kehto spends a prompt token. For a rule editor, call `resolve_permission_rule` per scope. Deny the group if any item resolves to `Deny`, allow it if every item resolves to `Allow` and otherwise return `Ask`. Kehto then asks only for the remaining scopes.

A standing allow writes no grant. Keep rules separately from the grant store. Call `runtime.with_permissions(RuntimePermissions::rules_changed)` after a change to cancel live work and recheck affected admissions. Use `principals()` to list live callers, including callers with no stored decisions.

The runtime counts implicit interface access against its default budget of 128 requirements, leaving room for 127 distinct origins in a single relay request. The grant store defaults to 2,048 decisions with a share of 512 per applet. When space runs out, Kehto can forget older session decisions. Work already authorized can finish. The next request may ask again.

| Failure | What the host can do |
| --- | --- |
| `Denied` | Respect the decision or correct an invalid request. |
| `Cancelled` | Discard the result and close the prompt. |
| `Unavailable` | Check the UI, source registration and storage health. |
| `Busy` | Wait for queue space or a fresh rate budget. |
| `Capacity` | Review the grant table and free space. This outcome says nothing about user consent. |

### Persist and revoke

Implement `PermissionPersistence::load` and `persist` on a trusted host store. Return `Ok(None)` for a new installation. Atomically replace the serialized grant document on a successful write and return an error on failure. Kehto publishes a persistent decision only after storage succeeds.

Use `Runtime::with_permissions` to inspect `grants()`, call `revoke(id)` or `clear()` and process invalidations. Revocation removes local authority immediately. Revoking a persistent decision affects every live source of that verified principal and artifact. Clearing the store affects every source. Retire a displayed document when it loses admission.

If durable removal fails, tell the user, keep access closed and call `retry_persistence()` against the live snapshot. A restart can still load the old on-disk grant. If the original read failed, inspect the damaged or unsupported document before an explicit `clear()`. Retrying a failed read never writes an empty policy over unseen records.
