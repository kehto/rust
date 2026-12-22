---
phase: 02
slug: integration-and-release-checks
status: verified
threats_open: 0
asvs_level: 1
register_authored_at_plan_time: false
created: 2026-12-22
---

# Integration security review

The review checked the seven trust boundaries in the integration summary against local source and regression tests. The register was assembled retrospectively. Each entry identifies the control, the evidence and the party responsible for enforcing it.

## Trust boundaries and dispositions

| ID | Category and severity | Boundary | Evidence | Disposition |
| --- | --- | --- | --- | --- |
| T02-STRIDE-01 | Spoofing and tampering, critical | A gateway supplies an event and untrusted bytes | `crates/nip/src/nip5d/resolver.rs` authenticates the manifest and checks the signed hash before returning a verified artifact. `crates/nip/tests/resolver.rs` rejects invalid signatures and substituted bytes. | Mitigated |
| T02-STRIDE-02 | Spoofing and privilege escalation, high | A child requests a channel from the trusted parent | `crates/shell/src/bridge/admission.rs` creates a fresh registration from verified identity and grants. `crates/shell/src/projection/browser.js` binds one port from the exact source. `tests/browser/specs/{loading,transport}.spec.mjs` exercise isolation, bad handoffs and replacements. | Mitigated |
| T02-STRIDE-03 | Privilege escalation and tampering, high | Delayed messages cross a permission or registration change | `crates/runtime/src/delivery.rs` rechecks registration and revocable leases. `crates/runtime/tests/delivery.rs` and `crates/shell/tests/bridge/admission.rs` exercise regrant, closure and replacement. | Mitigated |
| T02-STRIDE-04 | Tampering and privilege escalation, high | A provider selects a relay or executes deferred work | `crates/runtime/src/relay/{plan,handler}.rs` validates WebSocket destinations, binds approval to the operation and rechecks deferred work. `crates/runtime/tests/{providers,relay_plans}.rs` verifies rejection and approved destinations. | Mitigated |
| T02-STRIDE-05 | Spoofing and disclosure, medium | A browser sends commands to the example | `examples/host-shell/src/{lib,http}.rs` binds loopback, checks host, origin and the per-session secret and bounds input. `examples/host-shell/tests/loopback.rs` rejects missing, duplicated or incorrect credentials and headers. | Mitigated |
| T02-STRIDE-06 | Privilege escalation and tampering, high | A release request reaches a registry | `.github/workflows/release.yml` defaults to a dry run, guards the repository and main branch, reruns CI and checks the tip. Only its publishing job uses the release environment. `scripts/release.test.mjs` covers wrong versions, package selection and checksum mismatches. | Mitigated |
| T02-STRIDE-07 | Unauthorized outbound access, high | An external provider resolves a network destination | The embedder controls DNS, redirects, socket binding, device access and native IPC. [Provider requirements](../../../docs/policies/RESOURCE-PROXY.md) and [host checks](../../../docs/alpha-status.md) specify these responsibilities. | Transferred to host |

## Audit trail

The independent Level 1 source review on 2026-12-22 found evidence for six mitigations and one documented transfer. No blocking items or accepted exceptions remain in this register. The review covered this implementation and its example. It cannot certify an external webview’s IPC configuration, live device access or a publisher’s account settings.
