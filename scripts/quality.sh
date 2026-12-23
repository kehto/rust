#!/usr/bin/env bash
# AIslop skips examples/ and tests/ during a root scan. Check the sample
# host, browser harness and Web comparison helpers separately.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target
status=0
reports=()
check_source_tree() {
  reports+=("$2")
  npx --yes aislop@0.12.0 ci "$1" > "$2" || status=$?
}
check_source_tree . target/aislop.json
check_source_tree examples/host-shell target/aislop-example.json
check_source_tree examples/flow-web target/aislop-flow.json
check_source_tree tests/browser target/aislop-browser.json
check_source_tree tests/parity target/aislop-parity.json
node --input-type=module - "${reports[@]}" <<'JS'
import { readFileSync } from 'node:fs';
for (const path of process.argv.slice(2)) {
  const report = JSON.parse(readFileSync(path, 'utf8'));
  console.log(`${path} scored ${report.score}/100 across ${report.coverage.supportedFiles} files`);
  for (const issue of report.diagnostics) {
    console.log(`${issue.filePath}:${issue.line} [${issue.rule}] ${issue.message}`);
  }
  for (const engine of ['format', 'lint', 'code-quality', 'ai-slop', 'security']) {
    if (report.engines[engine]?.skipped !== false) throw new Error('Missing AIslop engine ' + engine);
  }
  if (!report.scoreable || report.score !== 100 || report.diagnostics.length) {
    process.exitCode = 1;
  }
}
JS
exit "$status"
