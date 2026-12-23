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
const flowGuest = readFileSync(new URL('vendor/flow.js', projection), 'utf8');
const inspector = readFileSync(new URL('vendor/flow-payload.js', projection), 'utf8');
const flowAdapter = readFileSync(new URL('flow.js', projection), 'utf8');
const flowModule = 'const inspectFlowPayload = ' + inspector + ';\n' + flowAdapter;
const flowExample = readFileSync(new URL('../flow-web/host.js', example), 'utf8');
const inspectorLines = inspector.split('\n').length;
const [beforeDomains, afterDomains] = template.slice(template.indexOf('>') + 1, template.lastIndexOf('</script>'))
  .split('["__KEHTO_DOMAINS__"], /*__KEHTO_FLOW__*/null');

// WEB_APPROVAL_JS joins the two pinned Web modules and the Rust host adapter
// with a newline between each file. The patch map covers the vendor pair.
const approval = new URL('../../../crates/shell/src/approval/', import.meta.url);
const rules = readFileSync(new URL('vendor/rules.js', approval), 'utf8');
const ui = readFileSync(new URL('vendor/browser-approval.js', approval), 'utf8');
const adapter = readFileSync(new URL('adapter.js', approval), 'utf8');
const approvalVendor = rules + '\n' + ui;
const approvalScript = approvalVendor + '\n' + adapter;
const uiOffset = rules.split('\n').length;
const adapterOffset = approvalVendor.split('\n').length;

function changedLines(root, source) {
  const file = new URL('vendor/patch-lines.json', root);
  const patches = JSON.parse(readFileSync(file, 'utf8'));
  if (createHash('sha256').update(source).digest('hex') !== patches.sha256) {
    throw new Error('Stale patch map for ' + file.pathname);
  }
  return new Set(patches.lines);
}

const preludeEdits = 'vendor/prelude.html (local changes)';
const approvalEdits = 'approval/vendor (local changes)';
export const changes = {
  [preludeEdits]: changedLines(projection, template),
  [approvalEdits]: changedLines(approval, approvalVendor),
};

export function counters() {
  return {
    'flow.js': {}, 'vendor/flow-payload.js': {}, 'vendor/flow.js': {}, 'examples/flow-web/host.js': {},
    'browser.js': {}, 'port.js': {}, [preludeEdits]: {}, 'vendor/prelude.html': {},
    'approval/vendor/rules.js': {}, 'approval/vendor/browser-approval.js': {},
    [approvalEdits]: {}, 'approval/adapter.js': {},
    'examples/host-shell/web/desk.js': {}, 'examples/host-shell/applet/index.html': {},
  };
}

function add(target, line, count) {
  if (!Number.isSafeInteger(line) || line < 1 || !Number.isSafeInteger(count) || count < 0) {
    throw new Error('Invalid coverage counter on line ' + line);
  }
  target[line] = (target[line] ?? 0) + count;
}

export function merge(target, lines, offset = 0) {
  for (const [line, count] of Object.entries(lines)) {
    add(target, Number(line) - offset, count);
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

// Some patch sites are continuation lines of arrow functions. Istanbul
// normally attributes them to the enclosing statement's first line. Locate
// the innermost statement so constructing a facade never counts as calling it.
function splitModule(report, coverage, edits, locate) {
  const ordered = Object.entries(coverage.statementMap).sort(([, a], [, b]) =>
    b.start.line - a.start.line || b.start.column - a.start.column ||
    a.end.line - b.end.line || a.end.column - b.end.column);
  const starts = new Set();
  for (const line of changes[edits]) {
    const statement = ordered.find(([, { start, end }]) => start.line <= line && line <= end.line);
    if (!statement) throw new Error('Unmapped ' + edits + ' on line ' + line);
    const [id, { start }] = statement;
    starts.add(start.line);
    add(report[edits], line, coverage.s[id]);
  }
  for (const [line, count] of Object.entries(coverage.getLineCoverage())) {
    const number = Number(line);
    if (starts.has(number)) continue;
    const [file, offset = 0] = locate(number);
    add(report[file], number - offset, count);
  }
}

function splitPrelude(report, source, coverage) {
  // sync-prelude.mjs embeds port.js verbatim. Check the exact file and
  // attribute these lines to it once, outside the upstream template totals.
  const start = source.indexOf(port);
  if (start < 0 || start !== source.lastIndexOf(port)) throw new Error('Unrecognized embedded port.js');
  const offset = source.slice(0, start).split('\n').length - 1;
  const end = offset + port.trimEnd().split('\n').length;
  const guest = source.indexOf(flowGuest);
  const position = source.slice(0, guest).split('\n').length - 1;
  const length = guest < 0 ? 0 : flowGuest.split('\n').length - 1;
  splitModule(report, coverage, preludeEdits, line => {
    if (line > offset && line <= end) return ['port.js', offset];
    if (line > position && line <= position + length) return ['vendor/flow.js', position];
    return ['vendor/prelude.html', line > position ? length : 0];
  });
}

function splitApproval(report, coverage) {
  splitModule(report, coverage, approvalEdits, line => {
    if (line > adapterOffset) return ['approval/adapter.js', adapterOffset];
    if (line > uiOffset) return ['approval/vendor/browser-approval.js', uiOffset];
    return ['approval/vendor/rules.js'];
  });
}

async function collect(scripts, origin) {
  const report = counters();
  for (const script of scripts) {
    if (script.url === origin + '/projection.js' && script.source !== browser) {
      throw new Error('Loaded projection differs from browser.js');
    }
    if (script.source === browser) {
      merge(report['browser.js'], (await coverageFor(script)).getLineCoverage());
    } else if (script.source === 'export default ' + flowGuest) {
      merge(report['vendor/flow.js'], (await coverageFor(script)).getLineCoverage());
    } else if (script.source === flowModule) {
      const coverage = await coverageFor(script);
      for (const [line, count] of Object.entries(coverage.getLineCoverage())) {
        const number = Number(line);
        if (number <= inspectorLines) add(report['vendor/flow-payload.js'], number, count);
        else add(report['flow.js'], number - inspectorLines, count);
      }
    } else if (script.source === flowExample) {
      merge(report['examples/flow-web/host.js'], (await coverageFor(script)).getLineCoverage());
    } else if (script.url === origin + '/approval.js') {
      if (script.source !== approvalScript) throw new Error('Loaded approval module differs from WEB_APPROVAL_JS');
      splitApproval(report, await coverageFor(script));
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

export function measureAt(origin) {
  return async ({ page }, use, testInfo) => {
    if (!process.env.KEHTO_BROWSER_COVERAGE) return use();
    await page.coverage.startJSCoverage({ resetOnNavigation: false });
    await use();
    const report = await collect(await page.coverage.stopJSCoverage(), origin);
    writeFileSync(testInfo.outputPath('projection-lines.json'), JSON.stringify(report));
  };
}
