// Run against the built kehto/web checkout. No Node tooling is needed by cargo test.
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [web, mode] = process.argv.slice(2);
assert(web, 'Pass the root of a built kehto/web checkout');
const revision = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: web, encoding: 'utf8' }).trim();
assert.equal(revision, 'cce65053597a0145130761c2a3689e3a4649d55d');
const load = name => import(pathToFileURL(resolve(web, 'packages', name, 'dist/index.js')));
const acl = await load('acl');
const { createAclState } = await load('runtime');

// Exercise both the ACL library's published names and the runtime's actual
// persisted values. The named order differs from bit order, and bit 16 retired.
let saved;
const runtime = createAclState({
  load() { return ''; },
  persist(value) { saved = JSON.parse(value); },
}, 'restrictive');
for (const name of acl.ALL_CAPABILITIES) runtime.grant('', name, 'ff00', name);
assert(runtime.persist());
const grants = acl.ALL_CAPABILITIES.map(name => [name, saved.entries[name + ':ff00'].caps]);

// Include the complete literal web test matrix plus the parameterized FS and
// LLM tests and contract-specific requests, pushes and terminal replies.
const source = readFileSync(resolve(web, 'packages/acl/src/resolve.test.ts'), 'utf8');
const types = new Set([...source.matchAll(/resolveCapabilitiesNap\(\{ type: '([^']+)'/g)].map(m => m[1]));
assert(types.has('relay.publish') && types.has('nodot'), 'web test format changed');
const actions = {
  config: ['openSettings', 'registerSchema', 'schemaError', 'unsubscribe'],
  cvm: ['registry.call', 'registry.call.result', 'registry.list', 'registry.list.result', 'request.error'],
  dm: ['messages', 'subscribe', 'unsubscribe', 'unsubscribe.result', 'send.error'],
  fs: ['info', 'pickFile', 'pickFiles', 'pickDirectory', 'stat', 'list', 'read', 'watch',
    'unwatch', 'pickSaveFile', 'write', 'mkdir', 'remove', 'move'],
  inc: ['channel.open', 'channel.emit', 'channel.broadcast', 'channel.list', 'channel.close'],
  llm: ['select', 'describe', 'generate', 'cancel', 'delta'],
  notify: ['action', 'dismissed', 'controls', 'send.result'],
  relay: ['event', 'closed', 'eose', 'publish.result', 'query.result'],
  shell: ['init', 'ready'],
  storage: ['set.result', 'remove.result', 'get.result', 'keys.result'],
};
for (const [domain, names] of Object.entries(actions)) {
  for (const action of names) {
    const type = domain + '.' + action;
    types.add(type);
    if (domain === 'fs') types.add(type + '.error');
    if (domain === 'fs' || (domain === 'llm' && action !== 'delta')) types.add(type + '.result');
  }
}
const resolutions = [...types].sort().map(type => {
  const { senderCap, recipientCap } = acl.resolveCapabilitiesNap({ type });
  return [type, senderCap, recipientCap];
});

// Capture the permissive reader itself. Rust reports recovery separately
// so hosts can decide whether to adopt the state returned by the web API.
const entry = { caps: 1, blocked: false, quota: 524288 };
const snapshotWith = entries => JSON.stringify({ defaultPolicy: 'restrictive', entries });
const imports = [
  snapshotWith({}),
  snapshotWith({ 'chat:ff00': { ...entry, extra: true } }),
  snapshotWith({ 'publisher:chat:ff00': entry }),
  JSON.stringify(acl.createState('permissive')),
  snapshotWith({ 'chat:ff00': entry, 'private:key': { caps: 'secret' }, 'second:key': false }),
  snapshotWith({ 'chat:ff00': entry, 'private:key': null }),
  snapshotWith([]),
  snapshotWith([entry]),
  snapshotWith(null),
  '{"defaultPolicy":"invalid","entries":{}}',
  'malformed-private-json',
].map(input => [input, acl.deserialize(input)]);

const rows = records => records.map(record => '    ' + JSON.stringify(record)).join(',\n');
const snapshot = [
  '{',
  '  "revision": ' + JSON.stringify(revision) + ',',
  '  "grants": [', rows(grants), '  ],',
  '  "imports": [', rows(imports), '  ],',
  '  "resolutions": [', rows(resolutions), '  ]',
  '}',
  '',
].join('\n');
const file = new URL('./web.json', import.meta.url);
if (mode === '--write') writeFileSync(file, snapshot);
else assert.equal(readFileSync(file, 'utf8'), snapshot);
