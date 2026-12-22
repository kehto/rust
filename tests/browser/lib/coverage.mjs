// Collect passive V8 counters. Instrumenting the JS itself would change the
// global object and the private-channel checks the browser suite exercises.
import { readFileSync, writeFileSync } from 'node:fs';
import { parse } from 'acorn';
import { convert } from 'ast-v8-to-istanbul';
import istanbul from 'istanbul-lib-coverage';

const projection = new URL('../../../crates/shell/src/projection/', import.meta.url);
const browser = readFileSync(new URL('browser.js', projection), 'utf8');
const port = readFileSync(new URL('port.js', projection), 'utf8');
const template = readFileSync(new URL('vendor/prelude.html', projection), 'utf8');
const [beforeDomains, afterDomains] = template.slice(template.indexOf('>') + 1, template.lastIndexOf('</script>'))
  .split('["__KEHTO_DOMAINS__"]');

export function counters() {
  return { 'browser.js': {}, 'port.js': {}, 'vendor/prelude.html': {} };
}

export function merge(target, lines, offset = 0) {
  for (const [line, count] of Object.entries(lines)) {
    const number = Number(line) - offset;
    target[number] = (target[number] ?? 0) + count;
  }
}

async function executableLines(script) {
  const { source: code } = script;
  const report = await convert({
    ast: parse(code, { ecmaVersion: 'latest', sourceType: 'module' }),
    code,
    wrapperLength: 0,
    coverage: { ...script, url: 'file:///projection.js' },
  });
  const [file] = Object.values(report);
  return istanbul.createFileCoverage(file).getLineCoverage();
}

function splitPrelude(report, source, lines) {
  // sync-prelude.mjs embeds port.js verbatim. Check the exact file and
  // attribute these lines to it once, outside the upstream template totals.
  const start = source.indexOf(port);
  if (start < 0 || start !== source.lastIndexOf(port)) throw new Error('Unrecognized embedded port.js');
  const offset = source.slice(0, start).split('\n').length - 1;
  const end = offset + port.trimEnd().split('\n').length;
  const embedded = {};
  const vendor = {};
  for (const [line, count] of Object.entries(lines)) {
    if (Number(line) > offset && Number(line) <= end) embedded[line] = count;
    else vendor[line] = count;
  }
  merge(report['port.js'], embedded, offset);
  merge(report['vendor/prelude.html'], vendor);
}

export async function collect(scripts) {
  const report = counters();
  for (const script of scripts) {
    if (script.url === 'https://kehto.test/projection.js' && script.source !== browser) {
      throw new Error('Loaded projection differs from browser.js');
    }
    if (script.source === browser) {
      merge(report['browser.js'], await executableLines(script));
    } else if (script.url === 'about:srcdoc' && script.source?.startsWith(beforeDomains)
        && script.source.endsWith(afterDomains)) {
      splitPrelude(report, script.source, await executableLines(script));
    }
  }
  return report;
}

export async function measure({ page }, use, testInfo) {
  if (!process.env.KEHTO_BROWSER_COVERAGE) return use();
  await page.coverage.startJSCoverage({ resetOnNavigation: false });
  await use();
  const report = await collect(await page.coverage.stopJSCoverage());
  writeFileSync(testInfo.outputPath('projection-lines.json'), JSON.stringify(report));
}
