// Capture public @kehto/runtime denials after building kehto/web at cce65053.
// node crates/runtime/tests/denials-web.mjs /path/to/kehto-web > crates/runtime/tests/fixtures/denials.jsonl
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const dist = join(process.argv[2], 'packages/runtime/dist/index.js')
const { createRuntime } = await import(pathToFileURL(dist))
const sent = []
const runtime = createRuntime({
  sendToNapplet(window, message) { sent.push(message) },
  aclPersistence: { load: () => null, persist() {} },
  manifestPersistence: { load: () => null, persist() {} },
  legacyFirewall: {
    load() {}, persist() {}, resetInitBudget() {},
    evaluate() {
      return { decision: 'reject', action: 'block', ruleId: 'policy:deny',
        reason: 'napplet test-napp has deny policy — always rejected' }
    },
  },
})
runtime.sessionRegistry.register('sender', {
  windowId: 'sender', dTag: 'test-napp', aggregateHash: 'b'.repeat(64), type: 'nip5d',
  provenance: 'nip-5d', pubkey: '', origin: '', instanceId: 'slot', registeredAt: 0,
})

const wire = readFileSync(new URL('./fixtures/nap-directions.tsv', import.meta.url), 'utf8')
function dispatch(message) {
  runtime.handleMessage('sender', message)
  console.log(JSON.stringify({message, replies: sent.splice(0)}))
}

for (const row of wire.trim().split('\n')) {
  const [direction, type] = row.split('\t')
  if (direction === 'out') continue
  const message = {type, id: 'denied'}
  if (type.endsWith('.subscribe')) message.subId = 'subscription'
  if (type === 'common.getProfile') message.target = 'a'.repeat(64)
  if (type === 'keys.registerAction') message.action = {id: 'toggle'}
  if (type === 'intent.invoke') message.request = {action: 'open', archetype: 'profile'}
  if (type === 'intent.available') message.archetype = 'profile'
  dispatch(message)
}
dispatch({type: 'common.getProfile', id: 'npub', target: 'npub1bad'})
dispatch({type: 'relay.subscribe', id: 'missing'})
dispatch({type: 'keys.registerAction', id: 'missing'})
runtime.destroy()
