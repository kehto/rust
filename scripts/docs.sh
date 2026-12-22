#!/usr/bin/env bash
# Build the Markdown manual and the matching Cargo API in a single Pages artifact.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTDOCFLAGS="${RUSTDOCFLAGS:-} -D warnings"

node scripts/protocols.mjs --check
node scripts/check-docs.mjs
cargo test --locked --doc -p kehto-doc-tests
cargo doc --locked --workspace --all-features --no-deps \
  --exclude kehto-doc-tests --exclude kehto-parity \
  --exclude kehto-host-shell --exclude kehto-browser-fixture
npm --prefix docs run build
mkdir -p site/api
cp -R "${CARGO_TARGET_DIR:-target}/doc/." site/api/
node scripts/check-docs.mjs --built
