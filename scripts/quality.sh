#!/usr/bin/env bash
# Score the whole checkout, including the browser adapter.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target
result=target/aislop.json
status=0
npx --yes aislop@0.12.0 ci > "$result" || status=$?
node --input-type=module - "$result" <<'JS'
import { readFileSync } from 'node:fs';
const report = JSON.parse(readFileSync(process.argv[2], 'utf8'));
for (const issue of report.diagnostics) {
  console.log(`${issue.filePath}:${issue.line} [${issue.rule}] ${issue.message}`);
}
console.log(`AIslop ${report.score}/100 across ${report.coverage.supportedFiles} files`);
if (!report.scoreable || report.score !== 100 || report.engines['ai-slop']?.skipped !== false) {
  process.exitCode = 1;
}
JS
exit "$status"
