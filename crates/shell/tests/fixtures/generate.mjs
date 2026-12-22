// Run with the path to built kehto/web at cce65053597a0145130761c2a3689e3a4649d55d.
// Signing uses public test material. A new valid Schnorr signature can differ.
import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { observeWorker } from './observer.mjs';

const web = resolve(process.argv[2], 'packages', 'shell');
const shell = await import(pathToFileURL(resolve(web, 'dist/index.js')));
const load = createRequire(resolve(web, '../nip/package.json'));
const { finalizeEvent, getPublicKey, verifyEvent } = load('nostr-tools/pure');
const { naddrEncode } = load('nostr-tools/nip19');
const check = process.argv[3] === '--check';
const input = file => readFileSync(new URL(file, import.meta.url), 'utf8');
function output(file, value) {
  if (check) assert.equal(input(file), value, file);
  else writeFileSync(new URL(file, import.meta.url), value);
}
const save = (file, value) => output(file, JSON.stringify(value, null, 2) + '\n');

const address = { identifier: 'Chat:Á', kind: 35129, pubkey: 'ab'.repeat(32) };
const hint = { address: '35129:' + address.pubkey + ':' + address.identifier, relays: ['wss://relay.example'] };
const naddr = naddrEncode({ ...address, relays: hint.relays });
const requests = [
  ['napplet:profile/open?pubkey=abc%2B123'],
  ['napplet:feed/edit?query=a+b%20c&top=12&emoji=%F0%9F%93%9A&empty=&__proto__=x'],
  ['napplet:profile/open?#' + naddrEncode(address)],
  ['napplet:profile/open?tab=events#' + naddr],
  ['napplet:note/open#' + naddr, { payload: ['note'], handler: 'choose' }],
  ['napplet:dm/open', { handlerHint: hint, behavior: { reuse: false, focus: true } }],
  ['napplet:dm/open', { payload: null }],
  ['napplet:feed/edit', { payload: { count: 10 } }],
  ['napplet:invalid'], ['napplet:note/-open'], ['napplet:-a/go'],
  ['napplet:feed/edit?key=x&%6Bey=y'], ['napplet:feed/edit?key=x=2'],
  ['napplet:feed/edit?k=%FE'], ['napplet:feed/edit?k=%c'],
  ['napplet:feed/edit?k=x', { payload: {} }], ['napplet:feed/edit#'],
  ['napplet:feed/edit#' + naddr, { handlerHint: hint }],
  ['napplet:feed/edit#NADDR'], ['napplet:feed/edit#naddr10'],
  ['napplet:feed/edit#' + naddrEncode({ ...address, kind: 31990 })],
  ...[null, [], { unexpected: true }, { handler: '' }, { behavior: null }, { behavior: { modal: true } },
    { behavior: { focus: 1 } }, { handlerHint: null }, { handlerHint: { ...hint, extra: true } },
    { handlerHint: { address: '35129:d' } }, { handlerHint: { ...hint, relays: [''] } },
  ].map(options => ['napplet:feed/edit', options]),
];
save('web-intents.json', requests.map(([uri, options]) => {
  try {
    return { uri, options, value: shell.normalizeIntentUri(uri, options) };
  } catch (error) {
    return { uri, options, error: error.message };
  }
}));
save('web-shell.json', {
  topics: shell.TOPICS,
  hello: shell.NAPPLET_HELLO,
  maxDeferred: shell.MAX_DEFERRED_MESSAGES,
  capabilities: shell.buildShellCapabilities({}),
  custom: shell.resolveShellEnvironment({
    services: { theme: {}, config: {}, count: {} },
    capabilities: {
      disabledDomains: ['notify'],
      resolveEnvironment: () => ({ domains: ['count', 'shell', 'notify', 'theme', 'unknown'], services: ['count', 'theme'] }),
    },
  }, { dTag: 'theme', aggregateHash: 'abc' }),
});
const artifact = '<!doctype html><html><head><title>Shell test</title></head><body>Verified</body></html>\n';
const nested = artifact.replace('Verified', '<iframe></iframe>');
const update = artifact.replace('Verified', 'Updated');
output('artifact.html', artifact);
output('nested.html', nested);
output('theme-update.html', update);
for (const [name, required, extra = [], html = artifact, roles = []] of [
  ['theme', ['theme']], ['theme-update', ['theme'], [], update],
  ['empty', []], ['resource', ['resource']], ['two', ['theme', 'config']],
  ['peer', ['inc']],
  ['receiver', ['intent'], [], artifact, [['z', 'note'], ['i', 'napplet:note/open', 'event']]],
  ['optional', [], ['resource']], ['nested', ['theme'], [], nested],
]) {
  const hash = createHash('sha256').update(html).digest('hex');
  const revision = name === 'theme-update';
  const tags = [['x', hash], ['d', revision ? 'theme' : name], ...required.map(d => ['R', d]), ['O', 'shell'], ['O', 'storage']];
  tags.push(...extra.map(d => ['O', d]));
  tags.push(...roles);
  const template = { kind: 35129, created_at: revision ? 1700000001 : 1700000000, content: 'Shell test', tags };
  const secret = new Uint8Array(32).fill(17);
  if (check) {
    const event = JSON.parse(input(name + '.json'));
    const { id, sig, ...signed } = event;
    assert.deepEqual(signed, { ...template, pubkey: getPublicKey(secret) });
    assert.ok(id && sig && verifyEvent(event), name);
  } else {
    save(name + '.json', finalizeEvent(template, secret));
  }
}
save('web-observer.json', await observeWorker(shell, JSON.parse(input('theme.json'))));
