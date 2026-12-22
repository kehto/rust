# kehto-rate-limit

A Kehto host can limit operations and approval prompts independently. The host
chooses which budgets to install and supplies the verified subject, endpoint
lifecycle, focus and time. A passing check still requires ordinary authorization.

## Choose a budget

| Factory | Sustained allowance per subject and operation | Startup allowance across operations |
| --- | --- | --- |
| `default_rate_limit_config()` | 60 per minute, flag excess | 20 in three seconds, block excess |
| `default_prompt_rate_limit_config()` | 12 per minute, block excess | 8 in three seconds, block excess |

The operation preset scales background capacity and refill to one quarter.
The prompt preset treats foreground and background windows alike.

```rust
use kehto_rate_limit::{
    RateLimitMode, RateLimitObservation, create_rate_limiter, default_rate_limit_config,
};

fn main() -> Result<(), kehto_rate_limit::RateLimitError> {
    let mut operations = create_rate_limiter(default_rate_limit_config())?;
    let request = RateLimitObservation {
        subject: "35129:publisher:app".into(),
        operation: "link.open".into(),
        lifecycle: "frame:1".into(),
        elapsed_since_start_ms: 0.0,
        focused: true,
        now: 4_000.0,
    };
    let decision = operations.check(&request, RateLimitMode::Enforce)?;
    assert!(decision.allowed);
    operations.retire(&request.subject, &request.lifecycle);
    Ok(())
}
```

Use `RateLimitMode::Observe` to charge the same counters while converting a block
to an audit flag. Use `set_config` to change the next check while keeping existing
counters. Zero capacity always exceeds the operation budget. A zero startup window
disables the burst guard.

## Own the counters

`check` returns the decision. `evaluate` also returns a snapshot. For a pure
transition, pass your previous counters to `evaluate_rate_limit` and keep the
returned state. Start with `create_rate_limit_state()`.

Retire a lifecycle when its endpoint closes. This releases its startup count.
Opening the same applet in another frame leaves its spent operation tokens
in effect. A clock rollback cannot refill the same interval twice.

## Migrate stored behavioral rules

Use the `legacy` module when a host still has web firewall settings. The adapter
loads JSON on `load()` and writes it on `persist()`. Its counters stay in memory.
An invalid JSON shape restores the defaults. A numeric budget outside its
allowed range fails when evaluated, so independent deny rules survive a reload.
Storage writes are best effort.

```rust
use kehto_rate_limit::legacy::{Action, Decision, Observation, RateLimit, create_firewall_state};

fn main() -> Result<(), kehto_rate_limit::RateLimitError> {
    let mut adapter = create_firewall_state(None);
    adapter.set_rate_limit("chat", "relay:write", RateLimit {
        capacity: 1.0,
        window_ms: 5_000.0,
        action: Action::Block,
    });
    let event = Observation {
        napplet: "chat".into(), op_class: "relay:write".into(),
        focused: true, now: 1_000.0, ..Default::default()
    };
    assert_eq!(adapter.evaluate(&event)?.decision, Decision::Pass);
    assert_eq!(adapter.evaluate(&event)?.decision, Decision::Reject);
    Ok(())
}
```

A legacy allow rule skips content matchers. Startup and operation budgets
still apply. Legacy keys join the applet and operation with a colon, so callers
must avoid ambiguous pairs. For new installations use scoped permissions and
the pair-keyed `RateLimiter`. The runtime owns the once-per-instance migration
warning (`FW-RUNTIME-LEGACY-GATE-001`).

## Check web parity

Run `cargo test -p kehto-rate-limit` from the workspace. The replay checks
decisions and counter snapshots against the built web package. With a matching
web checkout, regenerate the fixture from the workspace root.

```sh
node crates/rate-limit/tests/web.mjs "$KEHTO_WEB" > crates/rate-limit/tests/web.json
```
