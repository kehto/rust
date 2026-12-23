// Exercise the real guards in isolated workspaces so no failure case can
// change committed pins, a running docs preview or the developer's Git index.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

const source = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8');

function fixture(t, script) {
  // CI keeps the scripts until the Node test runner reads their V8 counters.
  const parent = process.env.KEHTO_DOCS_TEST_PARENT;
  const cwd = mkdtempSync(join(resolve(parent ?? tmpdir()), 'kehto-docs-'));
  if (!parent) t.after(() => rmSync(cwd, { recursive: true }));
  const env = {
    ...process.env, CARGO_NET_OFFLINE: 'true', GIT_ALLOW_PROTOCOL: 'file',
    GIT_CONFIG_COUNT: '1', GIT_CONFIG_VALUE_0: 'https://github.com/',
    GIT_CONFIG_KEY_0: 'url.' + pathToFileURL(cwd + '/').href + '.insteadOf',
  };
  const options = { cwd, env, encoding: 'utf8' };
  function write(path, data) {
    mkdirSync(dirname(join(cwd, path)), { recursive: true });
    writeFileSync(join(cwd, path), data);
  }
  write(script, source(script));
  const run = (...args) => spawnSync(process.execPath, [script, ...args], options);
  return { write, run, options };
}

function success(result) {
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

test('the docs gate follows package versions, navigation, examples and generated links', t => {
  const { write, run, options } = fixture(t, 'scripts/check-docs.mjs');
  write('Cargo.toml', '[workspace]\nresolver="3"\nmembers=["crates/*","examples/host-shell"]\n');
  for (const [dir, name, publish] of [
    ['crates/rate-limit', 'kehto-rate-limit', true],
    ['examples/host-shell', 'kehto-host-shell', false],
  ]) {
    write(dir + '/Cargo.toml', '[package]\nname="' + name + '"\nversion="0.1.0"\npublish=' + publish);
    write(dir + '/src/lib.rs', '');
  }
  execFileSync('cargo', ['generate-lockfile'], options);
  const api = '/api/kehto_rate_limit/index.html';
  const guide = 'docs/packages/rate-limit.md';
  const navigation = 'docs/.vitepress/navigation.mjs';
  const links = 'export const navigation = [{items:[{link:"/"},{link:"/packages/rate-limit"}]}]';
  write(navigation, links + '\nexport const packages = ["rate-limit"]');
  write('crates/rate-limit/README.md', '[Reference](https://kehto.github.io/rust/)');
  write('docs/package.json', '{}');
  write('docs/node_modules/dependency/README.md', '[Ignored](./missing.md)');
  write('docs/index.md', '[Rate limiter](./packages/rate-limit.md#usage)\n```rust\nlet n = 1;\n```');
  write(guide, '| Version | `0.1.0` |\n[API](' + api + ')');
  write('tests/docs/src/lib.rs', '#[doc = include_str!("../../../docs/index.md")]\npub mod guide {}');
  write('site/index.html', '<a href="/rust/packages/rate-limit.html">Limiter</a>');
  write('site/packages/rate-limit.html', '<a href="/rust/">Home</a><a href="/rust' + api + '" target="_self">API</a>');
  write('site' + api, '<h1>kehto_rate_limit</h1>');
  assert.match(success(run()), /1 crates in the source tree/);
  assert.match(run('--built').stderr, /Web to Rust lookup needs site\/api\/web-index.json/);
  write('site/api/web-index.json', '{"rows":[], "notes":[]}');
  assert.match(success(run('--built')), /1 crates in the generated site/);

  write('site/packages/rate-limit.html', '<a href="/rust' + api + '">API</a>');
  assert.match(run('--built').stderr, /must bypass the client router for Rust API links/);
  write('site/packages/rate-limit.html', '<a href="' + api + '" target="_self">API</a>');
  assert.match(run('--built').stderr, /must include the Pages base path in Rust API links/);
  write('site' + api, '');
  write('site/index.html', '<img src="/rust/screenshot.png">');
  const broken = run('--built');
  assert.equal(broken.status, 1);
  assert.match(broken.stderr, /needs site\/api\/kehto_rate_limit\/index.html/);
  assert.match(broken.stderr, /needs site\/screenshot.png/);

  write(guide, '| Version | `0.0.1` |');
  write('tests/docs/src/lib.rs', '');
  write(navigation, links + '\nexport const packages = ["unknown"]');
  write('docs/orphan.md', '[Missing](./missing.md)');
  const stale = run();
  assert.equal(stale.status, 1);
  for (const message of [
    'Check version in ' + guide, 'Add Rust API link to ' + guide, 'Add rate-limit to navigation',
    'Unknown crate unknown', 'Missing sidebar entry for docs/orphan.md',
    'links to missing ./missing.md', 'Include docs/index.md in tests/docs/src/lib.rs',
  ]) assert.ok(stale.stderr.includes(message), stale.stderr);
  rmSync(join(options.cwd, guide));
  assert.match(run().stderr, /Missing docs\/packages\/rate-limit.md/);
});

test('protocol checks detect stale tables, untracked bindings, moved and missing refs offline', t => {
  const { write, run, options } = fixture(t, 'scripts/protocols.mjs');
  const projection = 'crates/shell/src/projection/mod.rs';
  const table = 'docs/reference/protocols.md';
  for (const path of ['protocols.lock.json', projection, table]) write(path, source(path));
  const lock = JSON.parse(source('protocols.lock.json'));
  success(run());
  write(table, 'stale');
  assert.match(run('--check').stderr, /Regenerate with/);
  success(run('--write'));
  assert.equal(readFileSync(join(options.cwd, table), 'utf8'), source(table));

  // Redirect Git's public URLs to bare repositories containing just the
  // advertised refs. file is the only allowed Git transport in this test.
  const naps = 'napplet/naps.git';
  const nips = 'nostr-protocol/nips.git';
  for (const repo of [naps, nips]) execFileSync('git', ['init', '--quiet', '--bare', repo], options);
  write(naps + '/refs/heads/master', lock.naps + '\n');
  for (const { commit, pr } of [lock.flowWeb, ...Object.values(lock.domains)]) {
    if (pr) write(naps + '/refs/pull/' + pr + '/head', commit + '\n');
  }
  write(nips + '/refs/pull/2303/head', lock.nip5d + '\n');
  write(nips + '/refs/pull/2287/head', lock.nip5a + '\n');
  assert.match(success(run('--live')), /All tracked draft heads/);
  write(nips + '/refs/pull/2303/head', lock.nip5a + '\n');
  rmSync(join(options.cwd, nips, 'refs/pull/2287/head'));
  const drift = run('--live');
  assert.equal(drift.status, 1);
  assert.match(drift.stderr, /NIP-5D .* -> [0-9a-f]{40}/);
  assert.match(drift.stderr, /NIP-5A .* -> missing/);

  delete lock.domains.intent;
  write('protocols.lock.json', JSON.stringify(lock));
  assert.match(run('--write').stderr, /Untracked intent/);
});
