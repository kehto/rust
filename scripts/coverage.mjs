// A percentage alone cannot detect an omitted workspace package.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';

const { packages } = JSON.parse(execFileSync('cargo', [
  'metadata', '--format-version', '1', '--no-deps', '--locked',
], { encoding: 'utf8' }));
const report = JSON.parse(readFileSync('target/coverage.json', 'utf8'));
const files = report.data.flatMap(section => section.files);
const expected = packages.filter(pkg => pkg.publish?.length !== 0 || pkg.name === 'kehto-host-shell');
for (const pkg of expected) {
  const src = join(dirname(pkg.manifest_path), 'src') + sep;
  const rows = files.filter(file => resolve(file.filename).startsWith(src));
  const lines = rows.reduce((count, row) => count + row.summary.lines.count, 0);
  if (!(lines > 0)) throw new Error('No instrumented Rust lines for ' + pkg.name);
  console.log(pkg.name, lines, 'instrumented lines');
}
