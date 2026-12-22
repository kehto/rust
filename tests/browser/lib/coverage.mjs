// Collect passive V8 counters. Instrumenting the JS itself would change the
// global object and the private-channel checks the browser suite exercises.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { parse } from 'acorn';
import { convert } from 'ast-v8-to-istanbul';
import istanbul from 'istanbul-lib-coverage';

const example = new URL('../../../examples/host-shell/', import.meta.url);
const desk = readFileSync(new URL('web/desk.js', example), 'utf8');
const applet = readFileSync(new URL('applet/index.html', example), 'utf8');
const scripts = [...applet.matchAll(/<script>([\s\S]*?)<\/script>/g)];
if (scripts.length !== 1) throw new Error('Expected one inline script in the signed example');
const inlineApplet = scripts[0][1];
const appletOffset = applet.slice(0, scripts[0].index).split('\n').length - 1;

const projection = new URL('../../../crates/shell/src/projection/', import.meta.url);
const browser = readFileSync(new URL('browser.js', projection), 'utf8');
const port = readFileSync(new URL('port.js', projection), 'utf8');
const template = readFileSync(new URL('vendor/prelude.html', projection), 'utf8');
const patches = JSON.parse(readFileSync(new URL('vendor/patch-lines.json', projection), 'utf8'));
if (createHash('sha256').update(template).digest('hex') !== patches.sha256) {
  throw new Error('Refresh patch-lines.json with sync-prelude.mjs before measuring the prelude');
}
export const localChanges = 'vendor/prelude.html (local changes)';
export const changedLines = new Set(patches.lines);
const [beforeDomains, afterDomains] = template.slice(template.indexOf('>') + 1, template.lastIndexOf('</script>'))
  .split('["__KEHTO_DOMAINS__"]');

export function counters() {
  return {
    'browser.js': {}, 'port.js': {}, [localChanges]: {}, 'vendor/prelude.html': {},
    'examples/host-shell/web/desk.js': {}, 'examples/host-shell/applet/index.html': {},
  };
}

export function merge(target, lines, offset = 0) {
  for (const [line, count] of Object.entries(lines)) {
    const number = Number(line) - offset;
    target[number] = (target[number] ?? 0) + count;
  }
}

async function coverageFor(script) {
  const { source: code } = script;
  const report = await convert({
    ast: parse(code, { ecmaVersion: 'latest', sourceType: 'module' }),
    code,
    wrapperLength: 0,
    coverage: { ...script, url: 'file:///projection.js' },
  });
  const [file] = Object.values(report);
  return istanbul.createFileCoverage(file);
}

// Four patch sites are continuation lines of arrow functions. Istanbul
// normally attributes them to the enclosing statement's first line. Locate
// the innermost statement so constructing a facade never counts as calling it.
function patchStatements(coverage) {
  const ordered = Object.entries(coverage.statementMap).sort(([, a], [, b]) =>
    b.start.line - a.start.line || b.start.column - a.start.column ||
    a.end.line - b.end.line || a.end.column - b.end.column);
  const local = {};
  const starts = new Set();
  for (const line of changedLines) {
    const statement = ordered.find(([, { start, end }]) => start.line <= line && line <= end.line);
    if (!statement) throw new Error('Unmapped prelude change on line ' + line);
    const [id, { start }] = statement;
    starts.add(start.line);
    local[line] = coverage.s[id];
  }
  return { local, starts };
}

function splitPrelude(report, source, coverage) {
  // sync-prelude.mjs embeds port.js verbatim. Check the exact file and
  // attribute these lines to it once, outside the upstream template totals.
  const start = source.indexOf(port);
  if (start < 0 || start !== source.lastIndexOf(port)) throw new Error('Unrecognized embedded port.js');
  const offset = source.slice(0, start).split('\n').length - 1;
  const end = offset + port.trimEnd().split('\n').length;
  const embedded = {};
  const vendor = {};
  const { local, starts } = patchStatements(coverage);
  for (const [line, count] of Object.entries(coverage.getLineCoverage())) {
    if (Number(line) > offset && Number(line) <= end) embedded[line] = count;
    else if (!starts.has(Number(line))) vendor[line] = count;
  }
  merge(report['port.js'], embedded, offset);
  merge(report[localChanges], local);
  merge(report['vendor/prelude.html'], vendor);
}

export async function collect(scripts) {
  const report = counters();
  for (const script of scripts) {
    if (script.url === 'https://kehto.test/projection.js' && script.source !== browser) {
      throw new Error('Loaded projection differs from browser.js');
    }
    if (script.source === browser) {
      merge(report['browser.js'], (await coverageFor(script)).getLineCoverage());
    } else if (script.source === desk) {
      merge(report['examples/host-shell/web/desk.js'], (await coverageFor(script)).getLineCoverage());
    } else if (script.url === 'about:srcdoc' && script.source === inlineApplet) {
      merge(report['examples/host-shell/applet/index.html'], (await coverageFor(script)).getLineCoverage(), -appletOffset);
    } else if (script.url === 'about:srcdoc' && script.source?.startsWith(beforeDomains)
        && script.source.endsWith(afterDomains)) {
      splitPrelude(report, script.source, await coverageFor(script));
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
