---
milestone: v0.1
milestone_name: Rust host toolkit
current_phase: 2
status: ready_for_review
---
# Project state

The source branch `feat/rust-port` is on [kehto/rust](https://github.com/kehto/rust/tree/feat/rust-port). The [integration report](./phases/02-integration-and-release-checks/02-VERIFICATION.md) records the local gates, protocol findings and scope of the port. Follow the [pull request and hosted checks](https://github.com/kehto/rust/pulls?q=is%3Apr+head%3Afeat%2Frust-port) for delivery.

The reference is kehto/web at `cce65053597a0145130761c2a3689e3a4649d55d`. Pages builds from `main`. Publishing a version requires a separate release dispatch.

### Quick Tasks Completed

| ID | Task | Date | Commit | Evidence |
| --- | --- | --- | --- | --- |
| 261222-sox | Offer explicit Web text compatibility for signed publications | 2026-12-22 | `ded3149` | [Verification](./quick/261222-sox-allow-opt-in-utf-8-replacement-after-nip/261222-sox-SUMMARY.md) |
