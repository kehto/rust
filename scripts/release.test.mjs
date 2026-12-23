import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pendingUploads, publishedVersions, releaseCrates } from './release.mjs';

const workspace = JSON.parse(execFileSync('cargo', [
  'metadata', '--format-version', '1', '--no-deps', '--locked',
], { encoding: 'utf8' }));
const crates = releaseCrates(workspace);
const [first, second] = crates;
const digest = createHash('sha256').update(readFileSync(first.manifest_path)).digest('hex');
const current = { name: first.name, vers: first.version, cksum: digest, yanked: false };
const older = { ...current, vers: '0.0.1' };

test('only public crates are selected and the requested version is exact', () => {
  assert.ok(crates.some((item) => item.name === 'kehto-runtime'));
  assert.ok(crates.every((item) => !['kehto-parity', 'kehto-host-shell', 'kehto-flow-web'].includes(item.name)));
  assert.throws(() => releaseCrates(workspace, ''), /expected/);
  assert.throws(() => releaseCrates(workspace, `v${first.version}`), /expected/);
  assert.throws(() => releaseCrates({ packages: [] }), /No publishable/);
});

test('rejects publishing a private path, a foreign registry or a mixed version', () => {
  for (const changes of [
    { manifest_path: 'examples/host-shell/Cargo.toml' },
    { publish: ['private'] },
    { name: 'kehto-..' },
    { version: older.vers },
  ]) {
    const packages = [first, { ...second, ...changes }];
    assert.throws(() => releaseCrates({ ...workspace, packages }), /Unexpected|expected/);
  }
});

test('registry lookup distinguishes absence from denied or malformed data', async () => {
  const lookup = (status, body) => publishedVersions(first.name, async (url) => {
    assert.equal(url, `https://index.crates.io/ke/ht/${first.name}`);
    return new Response(body, { status });
  });
  const records = [older, current].map((row) => JSON.stringify(row)).join('\n');
  assert.deepEqual(await lookup(200, records), [older, current]);
  assert.deepEqual(await lookup(404, ''), []);
  await assert.rejects(lookup(429, ''), /429/);
  await assert.rejects(lookup(200, '{}'), /Invalid registry/);
  await assert.rejects(lookup(200, ''), SyntaxError);
});

test('first uploads and trusted updates require the selected credential path', async () => {
  const fresh = () => [];
  const existing = () => [older];
  assert.deepEqual(await pendingUploads([first], 'bootstrap', fresh), [first.name]);
  assert.deepEqual(await pendingUploads([first], 'trusted', existing), [first.name]);
  await assert.rejects(pendingUploads([first], 'trusted', fresh), /initial publish/);
  await assert.rejects(pendingUploads([first], 'bootstrap', existing), /already exists/);
  await assert.rejects(pendingUploads([first], 'dry-run', fresh), /publish mode/);
});

test('a retry skips matching archives only and stops on a yanked or mismatched release', async () => {
  const resume = (row) => pendingUploads(
    [first, second], 'bootstrap', (name) => name === first.name ? [row] : [], () => digest,
  );
  assert.deepEqual(await resume(current), [second.name]);
  await assert.rejects(resume({ ...current, yanked: true }), /yanked/);
  await assert.rejects(resume({ ...current, cksum: digest.slice(1) }), /different archive/);
});

// Keep the real cargo package and checksum paths. No registry request or
// upload is possible from this temporary, dependency-free workspace.
function fixture(t) {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), 'kehto-release-')));
  t.after(() => rmSync(cwd, { recursive: true }));
  const env = { ...process.env, CARGO_NET_OFFLINE: 'true', CARGO_TARGET_DIR: join(cwd, 'target') };
  delete env.GITHUB_OUTPUT;
  writeFileSync(join(cwd, 'Cargo.toml'),
    '[workspace]\nresolver = "3"\nmembers = ["crates/acl", "examples/host-shell", "examples/flow-web"]\n');
  for (const [dir, name, publish] of [
    ['crates/acl', 'kehto-acl', true],
    ['examples/host-shell', 'kehto-host-shell', false],
    ['examples/flow-web', 'kehto-flow-web', false],
  ]) {
    mkdirSync(join(cwd, dir, 'src'), { recursive: true });
    writeFileSync(join(cwd, dir, 'Cargo.toml'), `[package]
name = "${name}"
version = "0.1.0"
edition = "2024"
publish = ${publish}
license = "MIT"
description = "Kehto release test"
repository = "https://github.com/kehto/rust"
`);
    writeFileSync(join(cwd, dir, 'src/lib.rs'), 'pub fn ready() -> bool { true }\n');
  }
  execFileSync('cargo', ['generate-lockfile'], { cwd, env });
  return { cwd, env, encoding: 'utf8' };
}

test('the CLI packages only public crates and resumes with the same archive', t => {
  const options = fixture(t);
  const script = join(workspace.workspace_root, 'scripts', 'release.mjs');
  const run = (...args) => spawnSync(process.execPath, [script, ...args], options);
  assert.equal(run('check', '0.1.0').status, 0);
  for (const invalid of [['publish'], ['plan'], ['plan', '0.1.0', 'dry-run']]) {
    assert.match(run(...invalid).stderr, /Expected check/);
  }
  const registry = join(options.cwd, 'registry.mjs');
  const output = join(options.cwd, 'output');
  const plan = () => spawnSync(process.execPath, [
    '--import', registry, script, 'plan', '0.1.0', 'bootstrap',
  ], options);
  writeFileSync(registry, 'globalThis.fetch = async () => new Response(null, { status: 404 })');
  const preview = plan();
  assert.equal(preview.status, 0, preview.stderr);
  assert.match(preview.stdout, /Pending uploads: kehto-acl\n/);
  options.env.GITHUB_OUTPUT = output;
  assert.equal(plan().status, 0);
  assert.equal(readFileSync(output, 'utf8'), 'packages=kehto-acl\n');
  execFileSync('cargo', ['package', '--locked', '-p', 'kehto-acl'], options);
  const archive = readFileSync(join(options.cwd, 'target/package/kehto-acl-0.1.0.crate'));
  const cksum = createHash('sha256').update(archive).digest('hex');
  const record = JSON.stringify({ name: 'kehto-acl', vers: '0.1.0', yanked: false, cksum });
  writeFileSync(registry, 'globalThis.fetch = async () => new Response(' + JSON.stringify(record) + ')');
  const resumed = plan();
  assert.equal(resumed.status, 0, resumed.stderr);
  assert.match(resumed.stdout, /Pending uploads: none/);
  assert.equal(readFileSync(output, 'utf8'), 'packages=kehto-acl\npackages=\n');
});

test('rechecking a version builds dependents against the current source', t => {
  const options = fixture(t);
  const { cwd, env } = options;
  const script = join(workspace.workspace_root, 'scripts', 'release.mjs');
  const registry = join(cwd, 'registry.mjs');
  env.TMPDIR = join(cwd, 'scratch');
  mkdirSync(env.TMPDIR);
  writeFileSync(registry, 'globalThis.fetch = async () => new Response(null, { status: 404 })');
  writeFileSync(join(cwd, 'Cargo.toml'), '[workspace]\nresolver = "3"\nmembers = ["crates/*"]\n');
  mkdirSync(join(cwd, 'crates/runtime/src'), { recursive: true });
  writeFileSync(join(cwd, 'crates/runtime/Cargo.toml'), `[package]
name = "kehto-runtime"
version = "0.1.0"
edition = "2024"
[dependencies]
kehto-acl = { path = "../acl", version = "0.1.0" }
`);
  const check = (...args) => spawnSync(process.execPath, ['--import', registry, script, ...args], options);
  for (const method of ['ready', 'enabled']) {
    writeFileSync(join(cwd, 'crates/acl/src/lib.rs'), `pub fn ${method}() -> bool { true }\n`);
    writeFileSync(join(cwd, 'crates/runtime/src/lib.rs'), `pub use kehto_acl::${method};\n`);
    execFileSync('cargo', ['generate-lockfile'], { cwd, env });
    const plan = check('plan', '0.1.0', 'bootstrap');
    assert.equal(plan.status, 0, plan.stderr);
    assert.match(plan.stdout, /Pending uploads: kehto-acl kehto-runtime/);
    assert.deepEqual(readdirSync(env.TMPDIR), []);
  }
  // A workspace publish checks the index even in dry-run mode. This offline
  // fixture must propagate that failure and still remove the temporary target.
  const preview = check('dry-run');
  assert.notEqual(preview.status, 0);
  assert.match(preview.stderr, /cargo publish --workspace --locked --registry crates-io --dry-run/);
  assert.match(preview.stderr, /offline/);
  assert.deepEqual(readdirSync(env.TMPDIR), []);
});

test('the coverage gate detects a missing public crate or omitted host', t => {
  const options = fixture(t);
  const script = join(workspace.workspace_root, 'scripts', 'coverage.mjs');
  mkdirSync(options.env.CARGO_TARGET_DIR);
  function report(dirs, functions = { count: 1, covered: 1 }) {
    const files = dirs.map(dir => ({
      filename: join(options.cwd, dir, 'src/lib.rs'),
      summary: { lines: { count: 1, covered: 1 }, functions },
    }));
    writeFileSync(join(options.cwd, 'target/coverage.json'), JSON.stringify({ data: [{ files }] }));
    return spawnSync(process.execPath, [script], options);
  }
  assert.match(report(['examples/host-shell']).stderr, /No instrumented Rust lines for kehto-acl/);
  assert.match(report(['crates/acl']).stderr, /No instrumented Rust lines for kehto-host-shell/);
  const partial = ['crates/acl', 'examples/host-shell'];
  assert.match(report(partial).stderr, /No instrumented Rust lines for kehto-flow-web/);
  const complete = [...partial, 'examples/flow-web'];
  assert.match(report(complete, { count: 0, covered: 0 }).stderr, /No instrumented Rust functions/);
  const rounded = { count: 46_052, covered: 46_051, percent: 100 };
  assert.match(report(complete, rounded).stderr, /covered 46051\/46052 functions/);
  assert.equal(report(complete).status, 0);
});
