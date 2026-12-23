import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { buildFlow } from './build-flow.mjs';

// Resolve Cargo's outputs instead of assuming a target directory, profile
// layout or executable extension. A build failure stops Playwright once.
export default function build() {
  const output = execFileSync('cargo', [
    'build', '--locked', '--message-format=json-render-diagnostics',
    '-p', 'kehto-browser-fixture', '-p', 'kehto-host-shell',
  ], {
    cwd: fileURLToPath(new URL('../../../', import.meta.url)),
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
    maxBuffer: 32 << 20,
  });
  const targets = output.trim().split('\n').map(line => JSON.parse(line))
    .filter(item => item.reason === 'compiler-artifact' && item.executable && item.target.kind.includes('bin'));
  function binary(name) {
    const target = targets.find(item => item.target.name === name);
    if (!target) throw new Error('Cargo did not report an executable for ' + name);
    return target.executable;
  }
  process.env.KEHTO_BROWSER_FLOW = buildFlow();
  process.env.KEHTO_BROWSER_DRIVER = binary('kehto-browser-fixture');
  process.env.KEHTO_BROWSER_EXAMPLE = binary('kehto-host-shell');
}
