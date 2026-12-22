// Capture the real web service envelopes, with deterministic local providers.
// node crates/services/tests/host/web-fixtures.mjs <built-kehto-web> [--write]
import assert from 'node:assert/strict'
import { readFile, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { setImmediate } from 'node:timers/promises'
import { pathToFileURL } from 'node:url'

const root = process.argv[2]
assert.ok(root, 'Pass the root of the pinned, built kehto/web checkout.')
const web = await import(pathToFileURL(resolve(root, 'packages/services/dist/index.js')))
const cases = {}
async function record(name, service, requests) {
  const handler = service.handler ?? service
  const steps = []
  // A web service may retain the creation callback to send later pushes.
  // Compare the observed delivery order at the endpoint across all callbacks.
  let replies
  let recipient
  for (const [window, request] of requests) {
    recipient = window
    replies = []
    handler.handleMessage(window, structuredClone(request), reply => {
      assert.equal(window, recipient, 'Unexpected cross-window message')
      replies.push(structuredClone(reply))
    })
    await setImmediate()
    steps.push({ window, request, replies })
  }
  replies = []
  service.destroy?.()
  cases[name] = steps
}

await record('theme', web.createThemeService(), [
  ['viewer', { type: 'theme.get', id: 'corr-1' }]
])

// Reuse the signed event checked by relay_web.mjs. Cache writes stay silent,
// and each read produces its own EOSE even on a failed lookup.
const { event } = JSON.parse(await readFile(new URL('../relay_web.json', import.meta.url), 'utf8'))
const stored = []
await record('cache', web.createCacheService({
  isAvailable: () => true,
  store: signed => stored.push(signed),
  query: async filters => {
    if (!filters.length) throw new Error('unavailable')
    return stored.filter(note => filters.some(filter => filter.kinds.includes(note.kind)))
  }
}), [
  ['writer', { type: 'relay.publish', id: 'p', event }],
  ['reader', { type: 'relay.subscribe', subId: 'notes', filters: [{ kinds: [1] }] }],
  ['reader', { type: 'relay.subscribe', subId: 'reactions', filters: [{ kinds: [7] }] }],
  ['reader', { type: 'relay.subscribe', subId: 'failed', filters: [] }]
])

await record('identity', web.createIdentityService({ getSigner: () => null }), [
  'getPublicKey', 'getRelays', 'getProfile', 'getFollows', 'getList',
  'getZaps', 'getMutes', 'getBlocked', 'getBadges'
].map(name => ['reader', {
  type: 'identity.' + name,
  id: 'corr-' + name,
  ...(name === 'getList' ? { listType: 'bookmarks' } : {})
}]))

await record('keys', web.createKeysService(), [
  ['editor', { type: 'keys.registerAction', id: 'r1', action: { id: 'editor.save', label: 'Save', defaultKey: 'ctrl+s' } }],
  ['editor', { type: 'keys.registerAction', id: 'r2', action: { id: 'editor.toggle', label: 'Toggle', defaultKey: 'shift+ctrl+k' } }],
  ['editor', { type: 'keys.registerAction', id: 'r3', action: { id: 'editor.escape', label: 'Escape', defaultKey: 'Escape' } }],
  ['editor', { type: 'keys.registerAction', id: 'r4', action: { id: 'editor.invalid', label: 'Invalid', defaultKey: 'Wrong+S' } }],
  ['editor', { type: 'keys.registerAction', id: 'r5', action: { id: '', label: 'Invalid' } }],
  ['reader', { type: 'keys.unregisterAction', actionId: 'editor.save' }],
  ['editor', { type: 'keys.unregisterAction', actionId: 'editor.save' }],
  ['editor', { type: 'keys.unregisterAction', actionId: 'editor.toggle' }]
])

await record('notify', web.createNotifyService(), [
  ['chat', { type: 'notify.send', id: 'n1', title: 'New message' }],
  ['chat', { type: 'notify.send', id: 'n2', title: 'New message', icon: 'https://example.com/avatar.png' }],
  ['chat', { type: 'notify.permission.request', id: 'p1', channel: 'messages' }],
  ['chat', { type: 'notify.dismiss', notificationId: 'other' }]
])

const schema = {
  $schema: 'https://json-schema.org/draft-07/schema#',
  type: 'object',
  properties: {
    theme: { type: 'string', enum: ['light', 'dark'], default: 'dark' },
    retries: { type: 'integer', minimum: 0, maximum: 5, default: 2 },
    nested: { type: 'object', default: { enabled: true }, properties: { enabled: { type: 'boolean' } } }
  }
}
await record('config', web.createConfigService({ getValues: () => ({}) }), [
  ['reader', { type: 'config.subscribe' }],
  ['reader', { type: 'config.registerSchema', id: 'r1', schema, version: 2 }],
  ['reader', { type: 'config.registerSchema', id: 'r2', schema, version: 1 }],
  ['reader', { type: 'config.registerSchema', id: 'r3', schema: { type: 'object', properties: { value: { type: 'string', pattern: '^abc$' } } } }],
  ['reader', { type: 'config.get', id: 'g1' }],
  ['reader', { type: 'config.unsubscribe' }],
  ['editor', { type: 'config.get', id: 'g2' }]
])

await record('media', web.createMediaService({ documentTarget: null }), [
  ['music', { type: 'media.session.create', id: 'm1' }],
  ['music', { type: 'media.session.create', id: 'm2', owner: 'shell' }],
  ['music', { type: 'media.session.create', id: 'm3', owner: 'shell', source: { url: 'https://example.com/live.mp3' } }],
  ['music', { type: 'media.session.create', id: 'm4', owner: 'napplet', sessionId: 's1', capabilities: ['play', 'pause', 'play'] }],
  ['other', { type: 'media.session.destroy', sessionId: 's1' }],
  ['music', { type: 'media.capabilities', sessionId: 's1', actions: ['seek', 'volume'] }],
  ['music', { type: 'media.session.destroy', sessionId: 's1' }],
  ['music', { type: 'media.session.create', id: 'm5', owner: 'napplet', sessionId: 's1' }]
])

const output = new URL('./web-fixtures.json', import.meta.url)
if (process.argv.includes('--write')) {
  await writeFile(output, JSON.stringify(cases, null, 2) + '\n')
} else {
  assert.deepEqual(cases, JSON.parse(await readFile(output, 'utf8')))
}
console.log('Verified', Object.values(cases).flat().length, 'Kehto web service exchanges.')
