import { execFileSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// The same artifact executed by all three browsers. A parent loads the module
// once. No fixture server, HTTP transport or Node callback participates in FLOW.
export function buildFlow() {
  const cwd = fileURLToPath(new URL('../../../', import.meta.url));
  const output = execFileSync('cargo', [
    'build', '--locked', '--message-format=json-render-diagnostics',
    '--target', 'wasm32-unknown-unknown', '-p', 'kehto-flow-web',
  ], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 32 << 20 });
  const wasm = output.trim().split('\n').map(line => JSON.parse(line))
    .find(item => item.target?.name === 'kehto_flow_web' && item.reason === 'compiler-artifact')
    .filenames.find(file => file.endsWith('.wasm'));
  const directory = join(dirname(wasm), 'flow-web');
  execFileSync('wasm-bindgen', ['--target', 'web', '--out-dir', directory, wasm]);
  return directory;
}
