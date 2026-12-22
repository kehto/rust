// Reproduce ContextVM wire examples and endpoint state against a built Kehto web.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))
const [echo, distro] = web.MOCK_CVM_SERVERS.map(row => row.server.pubkey)
const lookup = web.MOCK_CVM_SERVERS[1].tools[0].schemaHash
const options = {
  maxTimeoutMs: 120_000, serverRequestTimeoutMs: 1000, deniedServers: [web.mockPubkey('cvm:denied')],
}

let now = 0
const jobs = []
const scheduler = {
  schedule(ms, callback) {
    const job = { time: now + ms, callback }
    jobs.push(job)
    return () => { job.cancelled = true }
  },
}
const service = web.createMockCvmService({ ...options, clock: { now: () => now }, scheduler })
const steps = []
function record(action, ...args) {
  const offset = service.mock.sent.length
  let value
  if (action === 'message') service.handleMessage(args[0], args[1], () => {})
  else if (action === 'advance') {
    now += args[0]
    while (jobs.length && jobs[0].time <= now) {
      const job = jobs.shift()
      if (!job.cancelled) job.callback()
    }
  } else value = service[action](...args)
  steps.push({ action, args, value, sent: service.mock.sent.slice(offset) })
}
function send(type, fields = {}, window = 'one') {
  record('message', window, { type: 'cvm.' + type, id: 'm' + steps.length, ...fields })
}
function mcp(pubkey, message, options, window) {
  send('request', { server: { pubkey }, message: { jsonrpc: '2.0', ...message }, options }, window)
}

for (const query of [
  undefined, { search: 'CATaLog' }, { kinds: [] }, { kinds: [11317] }, { kinds: [11318] },
  { kinds: [1] }, { limit: 1, relays: ['wss://mirror.example'] }, { limit: 0 },
  { search: 3 }, { kinds: [-1] }, { relays: [1] }, { kinds: 1 }, [],
]) send('discover', { query })
record('emitNotification', 'one', echo, 'notifications/tools/list_changed')
record('emitServerRequest', 'one', echo, 'ping')
mcp(echo, { method: 'notifications/initialized' })
mcp(echo, { id: 1, method: 'ping' })
mcp(echo, { id: 1, method: 'ping' })
mcp(echo, { id: '1', method: 'tools/list' })
mcp(echo, { id: 'echo', method: 'tools/call', params: { name: 'echo', arguments: { text: 'hey' } } })
mcp(echo, { id: 2, method: 'tools/call', params: { name: 'echo' } })
mcp(echo, { id: 3, method: 'tools/call', params: { name: 'nope' } })
mcp(echo, { id: 4, method: 'resources/list' })
mcp(echo, { id: 5, method: 'unsupported' })
mcp(echo, { method: 'notifications/cancelled', params: { requestId: 1 } })
mcp(echo, { method: 'notifications/cancelled', params: { requestId: 9 } })
mcp(echo, { id: 1, method: 'ping' }, undefined, 'two')
record('emitNotification', 'one', echo, 'notifications/tools/list_changed', {})
record('emitServerRequest', 'one', echo, 'ping')
mcp(echo, { id: 'srv-1', result: {} }, undefined, 'two')
mcp(echo, { id: 'srv-1', result: {} })
mcp(echo, { id: 'srv-1', result: {} })
record('emitServerRequest', 'one', echo, 'ping', { echo: 'test' })
record('advance', 999)
record('advance', 1)
mcp(echo, { id: 'srv-2', result: {} })
record('emitServerRequest', 'two', echo, 'ping')
mcp(echo, { id: 'srv-3', error: { code: -32601, message: 'Method not found' } }, undefined, 'two')

mcp(distro, { id: 1, method: 'initialize' }, { timeoutMs: 120_000, initialize: true })
mcp(distro, { id: 2, method: 'tools/list' })
mcp(distro, { id: 3, method: 'resources/list' })
mcp(distro, { id: 4, method: 'resources/read', params: { uri: web.MOCK_CVM_SERVERS[1].resources[0].uri } })
mcp(distro, { id: 5, method: 'resources/read', params: { uri: 'mock://missing' } })
mcp(distro, {
  id: 6, method: 'tools/call',
  params: { name: 'distro.lookup', arguments: { query: 'Debian' }, _meta: { progressToken: 'p' } },
})
mcp(distro, { id: 7, method: 'tools/call', params: { name: 'distro.lookup' } })
mcp(distro, { id: 8, method: 'tools/call', params: { name: 'distro.checksum', arguments: { id: 'arch-2024-11' } } })
mcp(distro, { id: 9, method: 'tools/call', params: { name: 'distro.checksum', arguments: { id: 'missing' } } })

for (const query of [
  undefined, { schemaHash: lookup }, { schemaHash: 'nothex' }, { search: 'echo', limit: 1 },
  { family: 'distro' }, { family: '' }, { category: false }, { category: 'development' }, { limit: 0 },
]) send('registry.list', { query })
for (const selector of [
  {}, { family: 'echo' }, { family: 'missing' }, { schemaHash: '0'.repeat(64) },
  { family: 'other', schemaHash: lookup },
]) {
  send('registry.has', { selector })
  send('registry.describe', { selector })
}
const pin = { server: { pubkey: echo } }
send('registry.has', { selector: { schemaHash: lookup }, options: pin })
send('registry.describe', { selector: { family: 'distro' }, options: pin })
send('registry.describe', { selector: { family: 'distro' }, options: [] })
send('registry.call', { selector: { family: 'echo' }, tool: 'echo', args: { text: 'x' }, options: { cache: 'no-store', ...pin } })
send('registry.call', { selector: { family: 'echo' }, tool: 'echo', args: [] })
send('registry.call', { selector: { family: 'echo' }, tool: '' })
send('registry.call', { selector: { schemaHash: lookup }, tool: 'distro.lookup', args: { query: 'arch' } })
send('registry.call', { selector: { schemaHash: lookup }, tool: 'distro.checksum' })
send('registry.call', { selector: { family: 'other' }, tool: 'missing' })

for (const requestOptions of [
  [], { timeoutMs: 0 }, { timeoutMs: 300_001 }, { timeoutMs: 120_001 }, { initialize: 'yes' },
  { payment: 'maybe' }, { cache: 'bad' }, { server: { pubkey: echo, relays: false } },
]) mcp(echo, { id: 10, method: 'ping' }, requestOptions)
for (const pubkey of [options.deniedServers[0], 'short', web.mockPubkey('cvm:unknown')]) {
  mcp(pubkey, { id: 1, method: 'ping' })
}
for (const message of [
  undefined, [], { jsonrpc: '1.0' }, { jsonrpc: '2.0', id: null, method: 'ping' },
  { jsonrpc: '2.0', id: 1, method: 'ping', params: false }, { jsonrpc: '2.0', id: 1, result: {}, error: {} },
]) send('request', { server: { pubkey: echo }, message })
send('close', { server: { pubkey: 'invalid' } })
send('close', { server: { pubkey: echo } })
send('close', { server: { pubkey: echo } })
record('emitNotification', 'one', echo, 'notifications/tools/list_changed')
record('emitNotification', 'two', echo, 'notifications/tools/list_changed')
mcp(echo, { id: 1, method: 'ping' })
record('onWindowDestroyed', 'one')
record('onCapabilityRevoked', 'two', 'cvm:call')
mcp(distro, { id: 1, method: 'initialize' })
record('emitServerRequest', 'one', distro, 'ping')

const { sessions, serverRequests } = service.mock.state()
const data = JSON.stringify({ options, steps, sessions, serverRequests }, (_, value) => {
  if (value instanceof Map) return Object.fromEntries(value)
  if (value instanceof Set) return [...value]
  return value
}, 2) + '\n'
const file = new URL('../tests/web/cvm.json', import.meta.url)
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== data) throw new Error('CVM mock fixtures differ from web')
} else writeFileSync(file, data)
