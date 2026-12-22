# Deterministic mocks

Use mocks to simulate a provider, test an applet offline or exercise revocation while work is pending. The registry includes 38 service factories and three domains handled by the shell or runtime itself. Each test can choose a smaller set.

| Package | `kehto-mocks` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/mocks`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/mocks) |
| Reference | [Rust API](/api/kehto_mocks/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/mocks) |

## Choose the amount of shared state

| Need | Entry point |
| --- | --- |
| One handler with direct controls | A domain factory such as `create_mock_theme_service` |
| Several independent providers | `create_mock_nap_services(entries, options)` |
| A shared account, social data, clock and state backend | `create_mock_nap_environment(options)` |
| Only a persistence adapter | `create_mock_state_persistence()` |

```rust
use kehto_mocks::{MockOptions, create_mock_nap_environment};
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, create_runtime};

let env = create_mock_nap_environment(
    MockOptions::default().with_domains(["theme", "identity"]).with_seed(7),
);
let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    state_persistence: Box::new(env.state_persistence.clone()),
    ..Default::default()
});
env.register(&mut runtime);
assert!(runtime.has_service("identity"));
assert!(runtime.has_service("theme"));
assert!(!runtime.has_service("relay"));
env.reset_all();
```

Registration installs providers. The applet still needs a bound session and grants. `shell`, `storage` and `inc` use the real host machinery. The [protocol inventory](../reference/protocols.md) shows which simulated domains can also be projected into the browser.

## Write a reproducible test

1. Pin a seed, clock and user. Override only the service data a scenario needs.
2. Drive a request through a real runtime session. Direct `dispatch` is useful when testing a handler in isolation and skips runtime authorization.
3. Change the provider through the mock control, advance the simulated clock where supported and drain deliveries. Check destination, order and terminal state.
4. Revoke a grant, close the session or replace the window while an operation is pending. Verify that no old response reaches its successor. Reset shared state between cases.

Device, capture, transfer, settlement and mining fixtures are simulations. Generated artifacts, synthetic identifiers and placeholder signatures have no real-world authority. Some mock stores retain results across window retirement until reset. Use a real provider to test transport, durability, signing, user consent and hardware behavior.

[Cross-language comparisons](../parity.md) replay recorded controls, outbound messages and state against a pinned web implementation.
