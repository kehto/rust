// Capture public calls and all correlated replies and unsolicited changes in order.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== 'cce65053597a0145130761c2a3689e3a4649d55d') throw new Error('Unexpected kehto/web revision')
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))
const nip19 = createRequire(resolve(checkout, 'package.json'))('nostr-tools/nip19')
const scenarios = []
const clock = { now: () => web.MOCK_EPOCH_SECONDS * 1000 }
const image = web.LINUX_DISTROS[0]
const alice = web.mockPubkey('alice')

function scenario(domain, options, exercise) {
  const factory = web.MOCK_NAP_REGISTRY.find(entry => entry.domain === domain).create
  const mock = factory({ ...options, clock })
  const actions = []
  function call(method, fields = {}, windowId = 'a') {
    const message = { type: domain + '.' + method, id: String(actions.length + 1), ...fields }
    const before = mock.mock.sent.length
    mock.handleMessage(windowId, message, () => {})
    const sent = mock.mock.sent.slice(before)
    actions.push({ windowId, message, sent })
    return sent.at(-1)?.message
  }
  exercise(call)
  scenarios.push({ domain, options, actions })
}

scenario('fs', { limits: { maxReadBytes: 16, maxWatchCount: 1 } }, call => {
  const path = '/downloads/notes/message'
  call('info')
  call('pickFile')
  call('pickFiles', { options: { permissions: ['write', 'list'] } })
  call('pickDirectory')
  call('pickSaveFile', { options: { suggestedName: 'report.txt' } })
  call('stat', { path: '/downloads/iso/' + image.fileName })
  call('list', { path: '/downloads/iso' })
  call('read', { path: '/downloads/iso/' + image.fileName, options: { offset: 1018 } })
  const { watchId } = call('watch', { path: '/downloads', options: { recursive: true } })
  call('watch', { path: '/downloads' })
  call('mkdir', { path: '/downloads/notes' })
  call('write', { path, data: 'YWJj', options: { ifAbsent: true } }, 'b')
  call('write', { path, data: 'ZA==', options: { mode: 'append', ifRevision: 'r101' } })
  call('write', { path, data: 'Wg==', options: { mode: 'patch', offset: 5 } })
  call('stat', { path })
  call('read', { path })
  call('unwatch', { watchId }, 'b')
  call('move', { fromPath: path, toPath: '/downloads/notes/test' })
  call('remove', { path: '/downloads/notes', recursive: true })
  call('unwatch', { watchId })
  call('write', { path: '/media/no', data: '' })
})

scenario('resource', {}, call => {
  const nhash = web.parseHashtreeRef(image.sha256).cid.nhash
  const note = web.MOCK_EVENTS.find(event => event.kind === 1)
  call('info')
  for (const url of [
    image.mirrors[0], 'https://avatars.example.org/alice.png', 'data:text/plain,apple%20pie',
    'data:image/svg+xml,<svg/>', 'data:application/octet-stream;base64,AAEC/w==',
    'blossom:' + image.sha256 + '.iso', nhash, 'hashtree:' + nhash,
    'htree://' + nip19.npubEncode(alice) + '/distros/SHA256SUMS',
    'nostr:' + nip19.noteEncode(note.id), 'nostr:' + nip19.npubEncode(alice),
    'nostr:' + nip19.nprofileEncode({ pubkey: alice }), 'nostr:' + nip19.neventEncode({ id: note.id }),
    'https://localhost/a', 'data:,bad%zz', 'ftp://example.net', 'blossom:bad', 'nostr:oops'
  ]) call('bytes', { url })
  call('bytesMany', { urls: ['data:,A', 'https://example.net/missing', 'data:,A'] })
  call('bytesMany', { urls: [] })
  call('cancel', { id: '2' })
})

scenario('upload', { maxBytes: 4, mimeTypes: ['image/png', 'text/plain'] }, call => {
  const data = Uint8Array.of(0, 1, 2, 255)
  call('info')
  const { result } = call('upload', { request: { data, filename: 'abc.png' } })
  call('status', { uploadId: result.uploadId })
  call('status', { uploadId: result.uploadId }, 'b')
  call('upload', { request: { data, rail: 'nip96', mimeType: 'text/plain' } })
  call('upload', { request: { data, filename: 'abc.bin' } })
  call('upload', { request: { data, rail: 'unknown' } })
  call('upload', { request: { data: new Uint8Array(5) } })
})

scenario('upload', { staged: true }, call => {
  const { result } = call('upload', { request: { data: Uint8Array.of(65) } })
  call('status', { uploadId: result.uploadId })
})

scenario('blossom', {}, call => {
  const server = 'https://blossom.example.org'
  const other = 'https://files.example.org'
  const sha256 = image.sha256
  const payload = { data: Uint8Array.of(1, 2, 3, 4), type: 'image/png' }
  const request = (method, fields, origin = server) => call(method, { request: { server: origin, ...fields } }).result
  const servers = call('servers').result.servers
  call('addServer', { request: { server: other, position: 0 } })
  call('reorderServers', { servers: [...servers, other] })
  call('removeServer', { server: other })
  request('check', { sha256 })
  request('get', { sha256, range: 'bytes=100-105' })
  request('get', { sha256, range: 'bytes=-5' })
  request('get', { sha256, range: 'bytes=1024-' })
  request('checkUpload', { sha256, size: 12, type: 'image/png' })
  request('checkMedia', { sha256, size: 12, type: 'text/plain' })
  request('media', payload)
  const { descriptor } = request('upload', payload)
  request('upload', { ...payload, sha256: descriptor.sha256 })
  request('mirror', { url: descriptor.url }, other)
  request('get', { sha256: descriptor.sha256 }, other)
  request('delete', { sha256: descriptor.sha256 }, other)
  request('check', { sha256: descriptor.sha256 }, other)
  const page = request('list', { pubkey: alice, limit: 2 })
  request('list', { pubkey: alice, limit: 2, cursor: page.cursor })
})

scenario('blossom', { signedIn: false, servers: [] }, call => {
  call('servers')
  call('addServer', { request: { server: 'https://files.example.org' } })
  call('upload', { request: { server: 'https://files.example.org', data: new Uint8Array() } })
})

const output = new URL('../tests/web/files.json', import.meta.url)
const data = JSON.stringify(scenarios, (_, value) => {
  // Native JSON fixtures preserve the exact structured clone bytes.
  if (value instanceof ArrayBuffer) return [...new Uint8Array(value)]
  if (ArrayBuffer.isView(value)) return [...value]
  return value
}, 2) + '\n'
if (process.argv.includes('--check')) {
  if (readFileSync(output, 'utf8') !== data) throw new Error('Stale file mock fixtures')
} else writeFileSync(output, data)
