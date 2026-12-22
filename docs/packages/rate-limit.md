# Rate limits

Use `kehto-rate-limit` for time budgets on applet actions or permission prompts. The caller supplies the verified subject, operation, current focus, lifecycle and clock. The limiter needs no timer thread.

| Package | `kehto-rate-limit` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/rate-limit`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/rate-limit) |
| Reference | [Rust API](/api/kehto_rate_limit/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/rate-limit) |

## Choose a preset

| Preset | Sustained budget | Startup burst |
| --- | --- | --- |
| `default_rate_limit_config()` | 60 per minute for each subject and operation. Flag excess. | 20 in three seconds across operations. Block excess. |
| `default_prompt_rate_limit_config()` | 12 per minute. Block excess. | 8 in three seconds. Block excess. |

The operation preset reduces capacity and refill to a quarter in the background. The prompt preset uses the same limits in both states. Supply host-observed focus when evaluating a request.

## Wire it to a host

1. Use `create_rate_limiter` with a validated configuration. Keep prompt and operation counters separate.
2. Build a `RateLimitObservation` from the authenticated subject. Use consistent millisecond clocks and a distinct lifecycle for every document. Keep arbitrary request IDs out of the operation key.
3. Choose `RateLimitMode::Observe` during a trial to record whether an operation would have been blocked. Use `Enforce` to apply the selected action.
4. Retire the lifecycle when the view closes. Continue to enforce the subject's sustained budget across reloads.

Install the limiter alongside [scoped policy](../firewall-approvals.md) to charge operations independently of whether a prompt is needed. A passing time check never grants a capability.

The `legacy` module reads the older behavioral policy. Use it at the explicit import boundary described in the [compatibility register](../compatibility.md).
