# Roadmap

## Phases

- [x] **Phase 1: Rust workspace and host** — Implement and compare the crates, example, docs and delivery workflows in parallel.
- [ ] **Phase 2: Integration and release checks** — Verify the complete host across boundaries, close gaps and ship a reviewable branch.

## Phase Details

### Phase 1: Rust workspace and host
**Goal**: Preserve the composable toolkit and its observable contracts in Rust.
**Requirements**: PKG-01, PAR-01, WEB-01, APP-01, DOC-01
**Success Criteria**:
1. Each crate has a focused API with tests and package docs.
2. A signed fixture executes through the port and an example shell.
3. The web packages supply repeatable comparison data.

### Phase 2: Integration and release checks
**Goal**: Ship a reproducible source branch with measured coverage, parity and deployment checks.
**Depends on**: Phase 1
**Requirements**: TEST-01, SHIP-01
**Success Criteria**:
1. Local build, tests, coverage, docs, quality and package checks run.
2. A pushed branch, pull request and CI results record the verification and outstanding gaps.
