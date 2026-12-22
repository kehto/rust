// Capture public @kehto/runtime behavior from a built kehto/web checkout.
// Run node crates/runtime/tests/inc-web.mjs /path/to/kehto-web > crates/runtime/tests/inc-web.json
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const dist = join(process.argv[2], 'packages/runtime/dist/index.js')
const { createRuntime } = await import(pathToFileURL(dist))
const sent = []
let sequence = 0
const runtime = createRuntime({
  sendToNapplet(window, message) { sent.push([window, message]) },
  crypto: { randomUUID: () => (++sequence).toString(16).padStart(32, '0') },
  aclPersistence: { load: () => null, persist() {} },
  manifestPersistence: { load: () => null, persist() {} },
})

const sessions = [
  ['a', 'same-name', 'a'.repeat(64)],
  ['b', 'same-name', 'b'.repeat(64)],
  ['c', '', 'c'.repeat(64)],
]
for (const [windowId, dTag, aggregateHash] of sessions) {
  runtime.sessionRegistry.register(windowId, {
    windowId, dTag, aggregateHash, type: 'nip5d', provenance: 'nip-5d',
    pubkey: '', origin: '', instanceId: 'guid-' + windowId, registeredAt: 0,
  })
}

const steps = []
function dispatch(window, message) {
  runtime.handleMessage(window, message)
  const deliveries = sent.splice(0)
  steps.push({ window, message, deliveries })
  return deliveries.at(-1)?.[1]
}

const topic = 'napplet:profile/open'
dispatch('a', { type: 'inc.subscribe', id: 's1', topic })
dispatch('a', { type: 'inc.subscribe', id: 's2', topic })
dispatch('b', { type: 'inc.subscribe', id: 's3', topic })
dispatch('c', { type: 'inc.subscribe', id: 's4', topic: '' })
dispatch('b', { type: 'inc.emit', topic: topic + '?pubkey=raw' })
const peer = dispatch('b', {
  type: 'inc.emit', topic, sender: 'forged', payload: { pubkey: 'a b', plus: 'a+b' },
}).sender
const root = dispatch('c', { type: 'inc.emit', topic, payload: null }).sender
dispatch('a', { type: 'inc.unsubscribe', topic })
dispatch('b', { type: 'inc.emit', topic })
dispatch('a', { type: 'inc.channel.open', id: 'missing', target: 'unknown' })
const ab = dispatch('a', { type: 'inc.channel.open', id: 'ab', target: peer, peer: 'forged' })
const ac = dispatch('a', { type: 'inc.channel.open', id: 'ac', target: root })
dispatch('a', { type: 'inc.channel.list', id: 'all' })
dispatch('b', { type: 'inc.channel.list', id: 'inbound' })
dispatch('c', { type: 'inc.channel.emit', channelId: ab.channelId, payload: 'forged' })
dispatch('c', { type: 'inc.channel.close', channelId: ab.channelId })
dispatch('b', { type: 'inc.channel.emit', channelId: ab.channelId, sender: 'forged' })
dispatch('a', { type: 'inc.channel.broadcast', payload: [null, true, { count: 7 }] })
dispatch('c', { type: 'inc.channel.close', channelId: ac.channelId })
dispatch('b', { type: 'inc.channel.close', channelId: ab.channelId })
dispatch('a', { type: 'inc.channel.close', channelId: ab.channelId })
dispatch('a', { type: 'inc.channel.list', id: 'none' })
dispatch('b', { type: 'inc.channel.open', id: 'loop', target: peer })
dispatch('b', { type: 'inc.channel.list', id: 'loop-list' })
process.stdout.write(JSON.stringify({ sessions, steps }, null, 2) + '\n')
