---
phase: 02-integration-and-release-checks
plan: 02
wave: 1
autonomous: true
requirements: [TEST-01, DOC-01, SHIP-01]
---
# Verify and deliver the Rust port

1. Recheck the public API comparison and binding inventory. Exercise retirement, replacement, cancellation, provider and policy changes across the worker and browser boundary.
2. Build the manual and Cargo API as one Pages artifact. Verify every crate guide, navigation link and Rust example. Exercise a local preview including a Rust API link, search and mobile layout.
3. Rebuild the pinned Web worktree, recapture deterministic vectors and inspect every intentional difference. Run native and browser conformance in both shell variants. Retain the upstream spec findings.
4. Run formatting, all features and supported no-default configurations, tests, Clippy, dependency audits, AIslop and the complete line coverage gates. Verify the signed example under all three browser engines. Fix failures and repeat affected gates.
5. Check every public archive with Cargo's workspace dry run. Verify release sequencing without uploading. Validate workflow syntax and Pages configuration.
6. Review the diff, stage only intended paths and push the source branch to kehto/rust. Open a PR containing verification evidence and pinned spec dependencies. Check hosted jobs and fix any failures.
