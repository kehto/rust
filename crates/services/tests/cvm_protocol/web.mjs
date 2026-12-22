// Rebuild using node crates/services/tests/cvm_protocol/web.mjs /path/to/kehto/web
// after building kehto/web at cce65053597a0145130761c2a3689e3a4649d55d.
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const path = resolve(process.argv[2], 'packages/services/dist/index.js')
const { computeCvmToolSchemaHash, createCvmService } = await import(pathToFileURL(path))
const server = { pubkey: '60517f64548279854ee9a122531e4d1a413e3dc956e2d0a450217420623ca688', relays: ['wss://relay.example'] }
const weather = {
  name: 'get_weather',
  inputSchema: { properties: { location: { type: 'string' } }, required: ['location'] },
  outputSchema: { properties: { temperature: { type: 'number' } }, required: ['temperature'] },
}
const tools = [
  weather,
  { name: 'i18n', inputSchema: { '😀': true, '\ue000': 1e30, minimum: 1e-8, maximum: 1e19, 'x-test': false, default: null } },
  { name: 'simple', inputSchema: { $defs: { test: { type: 'string' } }, properties: { a: { $ref: '#/$defs/test' } } } },
]
const hashes = await Promise.all(tools.map(async (tool) => ({ tool, hash: await computeCvmToolSchemaHash(tool) })))
const schemaHash = hashes[0].hash
const registry = [{ family: 'weather', server, tools: [{ name: weather.name, schemaHash }] }]
const transport = {
  planRequest: (remote) => remote.relays ?? [],
  planDiscover: (query) => query?.relays ?? [],
  async discover() { return [] },
  async request(_, message) {
    const { method, id } = message
    const reply = { jsonrpc: '2.0', id }
    if (method === 'tools/list') return { ...reply, result: { tools: [weather] } }
    if (method === 'failed') return { ...reply, error: { code: -32602, message: 'bad params' } }
    return { ...reply, result: { content: [] } }
  },
  async close() {},
  async publish() {},
  onEvent() { return { close() {} } },
}
const service = createCvmService({ transport, registry })
async function trace(messages) {
  const traces = []
  for (const message of messages) {
    const reply = await new Promise((resolve) => service.handleMessage('a', message, resolve))
    traces.push({ message, reply })
  }
  return traces
}
const selector = { family: 'another-host-name', schemaHash }
const operations = await trace([
  { type: 'cvm.registry.has', id: 'check', selector },
  { type: 'cvm.registry.describe', id: 'describe', selector },
  { type: 'cvm.registry.list', id: 'list', query: selector },
  { type: 'cvm.registry.call', id: 'call', selector, tool: weather.name, args: { location: 'Budapest' } },
  { type: 'cvm.registry.call', id: 'mismatch', selector, tool: 'wrong' },
])
function request(id, method) {
  return { type: 'cvm.request', id: 'r' + id, server, message: { jsonrpc: '2.0', id, method } }
}
const requests = await trace([
  request(7, 'tools/call'),
  request(7, 'tools/call'),
  request(8, 'failed'),
  { ...request(9), message: { jsonrpc: '2.0', method: 'notifications/initialized' } },
  { ...request(10, 'ping'), options: { timeoutMs: 0 } },
  { type: 'cvm.close', id: 'close', server },
  request(7, 'tools/call'),
])
service.dispose()
const file = new URL('web.json', import.meta.url)
const data = JSON.stringify({ hashes, registry, operations, requests }, null, 2) + '\n'
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== data) throw new Error('CVM fixtures differ from the built web package')
} else {
  writeFileSync(file, data)
}
