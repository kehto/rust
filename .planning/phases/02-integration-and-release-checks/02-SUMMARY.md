---
phase: 02-integration-and-release-checks
plan: 02
requirements-completed: [DOC-01, TEST-01]
---

# Verify the host and prepare delivery

The integrated workspace packages eleven crates. Field desk composes the same native runtime, sandbox and prelude as the libraries. The test host uses a signed fixture, an optional shell domain, explicit grants and a private transport. The Web reference is `kehto/web@cce65053597a0145130761c2a3689e3a4649d55d`.

## What the checks found

- A service could retain delegated authority across revocation and restoration. A per-operation signal now expires when any required authority is lost. The tests cover the gap between approval and delivery, worker handoff, changes of registration and replacement of a service.
- Under permission contention the worker could send a duplicate wake for an old result. It now rearms notifications in mailbox order. The stricter contention regression passed 500 successive runs and another 250 with instrumentation.
- A missing network executor could forward a relay request without giving the handler the approved destinations. Network handlers now implement planning and execution together through `RelayPlanningServiceHandler`. Tests compare the Web refusal envelopes, require an approved plan before signing and verify that the ordinary handler stays idle.
- A Rust API link in the manual could land on the client router's 404 page. The built site checks the Pages base path and opens rustdoc directly. The new API lookup reads the same signature index as the comparison job. Browser tests exercise filters, both languages' spellings, a Rust method anchor and the mobile layout.
- The minimum compiler exposed a missing return type in an approval example. All examples now run under the declared minimum version. CLI tests simulate a failed channel write deterministically.
- Repeating a Cargo package check could use a cached dependency from an earlier candidate that shared its version. Both the dry run and release planner now use a fresh target. A two-crate fixture repeats the check after renaming a public function.

## Evidence

The first fully covered integration run measured 46,052 Rust lines and 5,910 functions. The gate compares exact counts, runs against all publishable crates and includes the host example. The final counts and checks belong in the verification report. Rust coverage, browser coverage, API candidate counts and protocol behavior measure different things.

The native and Chromium conformance targets retain two upstream findings, one per shell variant. The [conformance guide](../../../docs/packages/conformance.md) explains their scope. The [protocol table](../../../docs/reference/protocols.md) pins every source. The [parity guide](../../../docs/parity.md) records deliberate differences and migration advice.

The repository started empty. The license bootstrap is on `main`. The complete port is delivered as a feature branch for review. The Pages environment is configured to use Actions. The release workflow defaults to a dry run and separates the first publication from later trusted uploads.

## Threat Flags

The host trusts only verified artifacts, registered transport identities and host-owned decisions. Browser inputs, relay responses, gateway content, provider errors and delayed worker replies can be stale or untrusted. The review covers artifact admission, iframe isolation, approval authenticity, revocation and delivery ordering, service scope, the example's loopback controls and release credentials. A consuming host still owns native IPC restrictions, network policy and device access.
