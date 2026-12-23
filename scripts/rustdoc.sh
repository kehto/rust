#!/usr/bin/env bash
# The manual and Web API comparison use the same public Rust API.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTDOCFLAGS="${RUSTDOCFLAGS:-} -D warnings"

cargo doc --locked --workspace --all-features --no-deps \
  --exclude kehto-doc-tests --exclude kehto-parity \
  --exclude kehto-host-shell --exclude kehto-flow-web --exclude kehto-browser-fixture
