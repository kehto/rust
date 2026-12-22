// Capture live host overrides at kehto/web cce65053, NAP-RELAY #2 at 9f30b35.
// node crates/runtime/tests/config-web.mjs /path/to/kehto-web > crates/runtime/tests/fixtures/config.jsonl
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { setImmediate } from 'node:timers/promises'

const dist = join(process.argv[2], 'packages/runtime/dist/index.js')
const { createRuntime } = await import(pathToFileURL(dist))
const sent = []
let config = {}
let reads = 0
let writes = 0
let sequence = 0
Date.now = () => 1_234_567_890_000
const runtime = createRuntime({
  sendToNapplet(window, message) { sent.push(message) },
  aclPersistence: { load: () => null, persist() {} },
  manifestPersistence: { load: () => null, persist() {} },
  crypto: { randomUUID: () => (++sequence).toString(16).padStart(32, '0') },
  getConfigOverrides() { reads++; return config },
  auth: { getSigner: () => ({
    signEvent: (template) => ({...template, id: template.content.repeat(64)}),
  }) },
  relayPool: {
    isAvailable: () => true,
    selectRelayTier: () => [],
    publishToRelays() { writes++ },
  },
})
runtime.sessionRegistry.register('sender', {
  windowId: 'sender', dTag: 'test-napp', aggregateHash: 'b'.repeat(64), type: 'nip5d',
  provenance: 'nip-5d', pubkey: '', origin: '', instanceId: 'slot', registeredAt: 0,
})

async function capture(settings, action) {
  config = settings
  if (typeof action === 'string') runtime.injectEvent('sync', action)
  else runtime.handleMessage('sender', action)
  await setImmediate()
  const replies = sent.splice(0).map(reply => {
    if (!reply.events) return reply
    return { type: reply.type, id: reply.id, contents: reply.events.map(item => item.event.content) }
  })
  console.log(JSON.stringify({config, action, replies, writes, reads}))
}

const publish = (content) => ({
  type: 'relay.publish', id: 'post',
  event: { kind: 29000, created_at: 1_234_567_870, content, tags: [] },
})
const query = {type: 'relay.query', id: 'history', filters: [{kinds: [29000]}]}
await capture({replayWindowSeconds: 19}, publish('a'))
await capture({replayWindowSeconds: 20}, publish('a'))
await capture({}, publish('a'))
await capture({ringBufferSize: 1}, publish('b'))
await capture({}, query)
await capture({ringBufferSize: 1}, 'local')
await capture({}, 'again')
await capture({}, query)
await capture({}, publish('c'))
await capture({}, query)
runtime.destroy()
