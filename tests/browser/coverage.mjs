// Run the same browser suite as npm test, with passive Chromium coverage.
import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { changedLines, counters, localChanges, merge } from './lib/coverage.mjs';

const cli = createRequire(import.meta.url).resolve('@playwright/test/cli');
const run = spawnSync(process.execPath, [cli, 'test', '--project=chromium'], {
  env: { ...process.env, KEHTO_BROWSER_COVERAGE: '1' },
  stdio: 'inherit',
});
if (run.error) throw run.error;
if (run.status !== 0) process.exit(run.status ?? 1);

const dir = resolve(process.env.KEHTO_BROWSER_RESULTS ?? 'test-results');
const totals = counters();
for (const path of readdirSync(dir, { recursive: true })) {
  if (!path.endsWith('projection-lines.json')) continue;
  const report = JSON.parse(readFileSync(resolve(dir, path), 'utf8'));
  for (const file of Object.keys(totals)) merge(totals[file], report[file]);
}

for (const line of changedLines) {
  if (!Object.hasOwn(totals[localChanges], line)) {
    throw new Error('No coverage data for locally changed prelude line ' + line);
  }
}

const summary = {};
for (const [file, lines] of Object.entries(totals)) {
  const total = Object.keys(lines).length;
  if (!total) throw new Error('No executable lines recorded for ' + file);
  const missed = Object.keys(lines).filter(line => lines[line] === 0);
  const covered = total - missed.length;
  const informational = file === 'vendor/prelude.html';
  summary[file] = { covered, total, missed, informational };
  const percentage = (100 * covered / total).toFixed(2);
  const note = informational ? ' (upstream, informational)' : '';
  process.stdout.write(`${file} ${covered}/${total} ${percentage}%${note}\n`);
  if (!informational && missed.length) {
    process.stderr.write(`${file} uncovered lines ${missed.join(', ')}\n`);
    process.exitCode = 1;
  }
}
writeFileSync(resolve(dir, 'projection-coverage.json'), JSON.stringify(summary, null, 2) + '\n');
