#!/usr/bin/env bash
# The reference checkout must already be built at the pinned Web revision.
set -euo pipefail
web=$(cd "${1:?Pass the path to the built kehto/web checkout}" && pwd -P)
cd "$(dirname "$0")/.."

scripts/rustdoc.sh
KEHTO_WEB="$web" node --test --experimental-test-coverage \
  --test-coverage-include=scripts/parity.mjs --test-coverage-include='tests/parity/web/*.mjs' \
  --test-coverage-lines=100 --test-coverage-branches=100 --test-coverage-functions=100 \
  scripts/parity.test.mjs tests/parity/web/roundtrip.test.mjs crates/shell/src/projection/binding.test.mjs
node crates/shell/src/projection/check-maintainers.mjs "$web"
cargo test --locked -p kehto-parity
