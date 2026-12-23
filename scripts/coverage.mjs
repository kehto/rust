// A percentage alone cannot detect an omitted workspace package.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';

const { packages } = JSON.parse(execFileSync('cargo', [
  'metadata', '--format-version', '1', '--no-deps', '--locked',
], { encoding: 'utf8' }));
const report = JSON.parse(readFileSync('target/coverage.json', 'utf8'));
const files = report.data.flatMap(section => section.files);
const examples = new Set(['kehto-host-shell', 'kehto-flow-web']);
const expected = packages.filter(pkg => pkg.publish?.length !== 0 || examples.has(pkg.name));
for (const pkg of expected) {
  const src = join(dirname(pkg.manifest_path), 'src') + sep;
  const rows = files.filter(file => resolve(file.filename).startsWith(src));
  for (const metric of ['lines', 'functions']) {
    const total = rows.reduce((count, row) => count + row.summary[metric].count, 0);
    if (!(total > 0)) throw new Error('No instrumented Rust ' + metric + ' for ' + pkg.name);
    for (const { filename, summary } of rows) {
      const { covered, count } = summary[metric];
      if (covered !== count) throw new Error(filename + ' covered ' + covered + '/' + count + ' ' + metric);
    }
    console.log(pkg.name, total, 'instrumented', metric);
  }
}
