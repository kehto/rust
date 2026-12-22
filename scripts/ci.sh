#!/usr/bin/env bash
# Local counterpart to the Linux workspace job. Install docs dependencies first.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTDOCFLAGS="${RUSTDOCFLAGS:-} -D warnings"

cargo fmt --all -- --check
cargo build --workspace --locked
cargo check --workspace --locked --all-features --all-targets
cargo clippy --workspace --locked --all-features --all-targets -- -D warnings
cargo test --workspace --locked --all-features
# Test these separately so the host crates cannot re-enable their adapters.
cargo test --locked -p kehto-acl --no-default-features
cargo test --locked -p kehto-conformance --no-default-features
cargo run --locked -p kehto-cli -- conformance --profile full --reporter json --out target/full.json
test -s target/full.json
# Keep the isolated guard scripts available until Node has read the V8 report.
(
  KEHTO_DOCS_TEST_PARENT=$(mktemp -d target/docs-checks.XXXXXXXX)
  export KEHTO_DOCS_TEST_PARENT
  trap 'rm -r -- "$KEHTO_DOCS_TEST_PARENT"' EXIT
  node --test --experimental-test-coverage \
    --test-coverage-include=scripts/release.mjs --test-coverage-include=scripts/coverage.mjs \
    --test-coverage-include="$KEHTO_DOCS_TEST_PARENT/*/scripts/*.mjs" \
    --test-coverage-lines=100 --test-coverage-branches=100 --test-coverage-functions=100 \
    scripts/*.test.mjs crates/shell/src/projection/binding.test.mjs
)
scripts/quality.sh
scripts/docs.sh
node scripts/parity.mjs audit
node scripts/release.mjs check
cargo publish --workspace --locked --registry crates-io --dry-run
