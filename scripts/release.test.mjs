import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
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
  assert.ok(crates.every((item) => item.name !== 'kehto-parity' && item.name !== 'kehto-host-shell'));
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
