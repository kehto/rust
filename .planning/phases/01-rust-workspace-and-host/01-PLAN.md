---
phase: 01-rust-workspace-and-host
plan: 01
wave: 1
autonomous: true
requirements: [PKG-01, PAR-01, WEB-01, APP-01, DOC-01]
---
# Rust workspace and host

1. Confirm upstream revisions, ensure a green reference build and map each package.
2. Implement policy, artifact verification and WM independently. Compare state transitions, parsers and error cases to the web reference.
3. Share a small service trait and a transport-independent runtime. Bind every dispatch to the live registration, visibility and access policy. Test revocation and stale deliveries.
4. Compose services, mocks, conformance targets and shell independently. Coordinate cross-crate signatures before implementing adapters.
5. Test the browser path with signed bytes, isolated srcdoc, early injection, port handshake and explicit teardown. Exercise an opinionated example.
6. Build a manual, package reference and generated rustdoc. Keep public status and comparison gaps visible.

Run per-crate tests, doctests, formatting, Clippy and coverage during implementation. Integration gates are phase 2.
