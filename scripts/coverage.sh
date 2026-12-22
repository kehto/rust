#!/usr/bin/env bash
# cargo-llvm-cov 0.9.4 includes the host binary under examples/ on request.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo llvm-cov --workspace --all-features --locked --no-cfg-coverage --no-report
mkdir -p target
cargo llvm-cov report --include-examples --json --summary-only --output-path target/coverage.json
cargo llvm-cov report --include-examples --show-missing-lines \
  --fail-under-lines 100 --fail-uncovered-lines 0
node scripts/coverage.mjs
