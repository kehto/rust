---
milestone: v0.1
milestone_name: Rust host toolkit
current_phase: 2
status: ready_for_review
---
# Project state

The source branch `feat/rust-port` is on [kehto/rust](https://github.com/kehto/rust/tree/feat/rust-port). The [integration report](./phases/02-integration-and-release-checks/02-VERIFICATION.md) records the local gates, protocol findings and scope of the port. Follow the [pull request and hosted checks](https://github.com/kehto/rust/pulls?q=is%3Apr+head%3Afeat%2Frust-port) for delivery.

The reference is kehto/web at `cce65053597a0145130761c2a3689e3a4649d55d`. Pages builds from `main`. Publishing a version requires a separate release dispatch.

Last activity: 2026-12-23 - Completed quick task 261223-75s for FLOW binding updates and private port retirement.

## Quick tasks

- [Bind authorized NAP-FLOW sessions](./quick/261223-1k1-bind-authorized-nap-flow-sessions/SUMMARY.md) implements the draft Web binding, Rust scheduler and offline Wasm host example.

### Quick Tasks Completed

| # | Description | Date | Commit | Directory |
|---|-------------|------|--------|-----------|
| 261223-75s | Keep the guest binding current and retire a FLOW processor on message errors | 2026-12-23 | 2861b62 | [261223-75s-keep-the-guest-binding-current-and-retir](./quick/261223-75s-keep-the-guest-binding-current-and-retir/) |
