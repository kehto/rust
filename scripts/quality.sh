#!/usr/bin/env bash
# AIslop ignores examples/ during a root scan. Score the sample host separately.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target
status=0
npx --yes aislop@0.12.0 ci > target/aislop.json || status=$?
npx --yes aislop@0.12.0 ci examples/host-shell > target/aislop-example.json || status=$?
node --input-type=module - target/aislop.json target/aislop-example.json <<'JS'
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
