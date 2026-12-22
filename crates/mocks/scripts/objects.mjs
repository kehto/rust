// Exercise the built @kehto/mocks package without reading the Rust fixture files.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))
const nip19 = createRequire(resolve(checkout, 'package.json'))('nostr-tools/nip19')
const alice = nip19.npubEncode(web.mockPubkey('alice'))
const root = 'htree://' + alice + '/distros'
const image = web.LINUX_DISTROS[0]
const hash = image.sha256
const key = web.mockHex('chk:' + hash)
const keyed = hash + ':' + key
const nhash = web.parseHashtreeRef(hash).cid.nhash
const references = [
  hash, keyed, nhash, 'hashtree:' + nhash, web.parseHashtreeRef(keyed).cid.nhash,
  root, root + '/SHA256SUMS#k=' + key, root + '#private', alice + '/distros/' + image.id,
  'htree://alice/docs%2F2026/note%20%C3%A5.md', 'htree://a/tree?', 'htree://a/tree/%zz',
  'htree://a/x:y', 'htree://a/#k=' + hash, root + '#link-visible', alice + '/', 'nhash1nope',
  'htree://alice', 'npub1bad/tree', hash + ':a', hash.toUpperCase(), ''
].map(value => [value, web.parseHashtreeRef(value)])

const identity = 'Fixture <fixture@example.org> 100 +0100'
const { commits, refs } = web.seedDistroNotesRepo(identity)
const vectors = { identity, commits, refs: Object.fromEntries(refs), references }


const clock = { now: () => web.MOCK_EPOCH_SECONDS * 1000 }
const b64 = text => Buffer.from(text).toString('base64')
const put = (path, data = 'Hi\n', mode = '100644') => ({
  action: 'put', path: b64(path), data: b64(data), mode
})
const remove = path => ({ action: 'delete', path: b64(path) })
vectors.scenarios = []

function scenario(domain, options, run) {
  const factory = web.MOCK_NAP_REGISTRY.find(entry => entry.domain === domain).create
  const mock = factory({ ...options, clock })
  const actions = []
  function perform(input, step) {
    const before = mock.mock.sent.length
    step()
    const sent = mock.mock.sent.slice(before)
    actions.push({ ...input, sent })
    return sent[0]?.message
  }
  function call(method, fields = {}, windowId = 'a') {
    const message = { type: domain + '.' + method, id: String(actions.length + 1), ...fields }
    return perform({ windowId, message }, () => mock.handleMessage(windowId, message, () => {}))
  }
  run(call, perform, mock)
  vectors.scenarios.push({ domain, options, actions })
}

scenario('git', {}, (call, perform, mock) => {
  for (const fields of [{ id: '' }, { id: 8 }, { source: 'file:///tmp/x' }, { source: 'ftp://example.org' }, { signer: 1 }]) call('open', fields)
  const { repository } = call('open', { source: 'https://git.example.org/distro-notes.git' }).result
  const op = (method, fields = {}, windowId) => call(method, { repository, ...fields }, windowId)
  const write = (method, request) => op(method, { request })
  const { entries } = op('refs').result
  const tip = entries[0].oid
  const tag = entries[1].oid
  const first = op('get', { oid: tag }).result.target
  const tree = op('get', { oid: tip }).result.commit.tree
  const page = op('get', { oid: tree, limit: 2 }).result
  const blob = page.entries[0].oid
  op('get', { oid: tree, limit: 2, cursor: page.next })
  op('get', { oid: blob })
  op('get', { oid: tag, limit: 1 })
  op('get', { oid: '0'.repeat(40) })
  op('get', { oid: 'a'.repeat(40) })
  op('read', { oid: blob, offset: 2, length: 10 })
  op('read', { oid: blob, offset: 9999, length: 2 })
  op('read', { oid: tip, offset: 0, length: 0 })
  op('read', { oid: tree, offset: 0, length: 512 })
  op('read', { oid: tip, offset: -1, length: 5 })
  op('read', { oid: blob, offset: 0, length: 1048577 })
  op('refs', {}, 'b')
  op('refs', { limit: 0 })
  const cursor = op('refs', { limit: 1 }).result.next
  op('refs', { cursor, limit: 2 })
  op('refs', { cursor: 'nonsense' })
  const commit = (parent, changes, message) => write('createCommit', { parent, changes, message }).result.oid
  const initial = commit(null, [put('README.md')], 'Initial\n')
  const second = commit(initial, [put('README.md', 'Hello\n')], 'Update README\n')
  op('get', { oid: second })
  const draft = { ref: 'refs/heads/draft', expected: null, oid: second }
  write('updateRef', draft)
  op('refs', { limit: 1, cursor })
  op('refs', { limit: 1, cursor })
  write('updateRef', draft)
  write('updateRef', { ...draft, expected: second, oid: null })
  for (const patch of [{ ref: 'refs/tags/x' }, { oid: null }, { expected: 'no' }, { oid: blob }, { force: 1 }]) write('updateRef', { ...draft, ...patch })
  op('updateRef')
  write('updateRef', { ref: entries[0].ref })
  const empty = commit(second, [remove('README.md')], 'Remove\n')
  op('get', { oid: empty })
  const next = commit(tip, [put('bin/run', 'echo test\n', '100755'), remove('notes/arch.md')], 'Notes\n')
  const last = commit(next, [remove('bin/run')], 'No bin\n')
  op('get', { oid: last })
  const remote = 'remote-1'
  const ref = entries[0].ref
  op('fetch', { remote, ref })
  op('fetch', { remote, ref: 'HEAD' })
  op('fetch', { remote: 'another', ref })
  op('fetch', { remote, ref: 'refs/heads/missing' })
  write('push', { remote, ref, oid: next })
  write('push', { remote, ref, oid: first })
  write('push', { remote, ref: 'refs/heads/topic', oid: first })
  op('fetch', { remote, ref })
  const proposal = { remote, target: ref, base: first, head: tip, title: 'Review', description: 'Add sums' }
  for (const patch of [{}, { base: tip }, { title: '' }, { target: 'refs/tags/v1' }]) write('propose', { ...proposal, ...patch })
  op('refs')
  op('close', {}, 'b')
  op('close')
  op('close')
  op('refs')
  const another = call('open').result.repository
  perform({ destroy: 'a' }, () => mock.onWindowDestroyed('a'))
  call('refs', { repository: another })
})

scenario('git', { publishPolicy: 'deny', pageSize: 1, identity }, call => {
  const { repository } = call('open').result
  const page = call('refs', { repository }).result
  call('refs', { repository, cursor: page.next })
  call('get', { repository, oid: commits[1] })
  call('push', { repository, request: { remote: 'remote-1', ...page.entries[0] } })
  call('propose', { repository, request: { remote: 'remote-1', target: page.entries[0].ref,
    base: commits[0], head: commits[1], title: 'Review', description: '' } })
})

scenario('git', {}, call => {
  const { repository } = call('open').result
  const [parent] = web.seedDistroNotesRepo().commits
  const changes = [
    [], [null], [{ action: 'put' }], [put('a', 'test', '040000')], [{ action: 'delete' }],
    [{ action: 'move' }], [put('a/.Git/config')], [put('a'), put('a')], [put('a/b'), put('a')],
    [remove('missing')], [remove('a/b')], [remove('notes')], [put('notes')], [put('README.md/a')],
    [{ ...put('a'), data: '!!' }], [put('a\\b')], [put('../secret')]
  ]
  for (const edit of changes) call('createCommit', { repository, request: { parent, changes: edit, message: 'Test' } })
  call('createCommit', { repository, request: { parent, changes: [put('x')], message: '' } })
})


scenario('hashtree', {}, call => {
  call('capabilities')
  call('parseRef', { ref: 'nope' })
  call('parseRef', { ref: keyed })
  for (const ref of [hash, keyed, nhash, root, root + '/missing', 'htree://invalid/distros',
    'htree://' + web.mockPubkey('alice') + '/other', 'f'.repeat(64)]) call('resolve', { ref })
  call('stat', { ref: root + '/SHA256SUMS' })
  call('list', { ref: 'garbage' })
  call('list', { ref: root + '/SHA256SUMS' })
  call('list', { ref: root, options: { recursive: true, limit: 3 } })
  call('read', { ref: root })
  call('read', { ref: root + '/' + image.id + '/' + image.fileName, options: { offset: 4, length: 10, maxBytes: 5 } })
  call('read', { ref: hash, options: { length: 2000000 } })
  call('pin', { request: { ref: root, label: 'distros' } })
  call('pin', { request: { ref: nhash } })
  call('pin', { request: { ref: root, label: 'selected' } })
  call('pin', { request: { ref: 'junk' } })
  call('pins')
  call('unpin', { ref: root })
  call('unpin', { ref: root })
})

scenario('hashtree', {}, call => {
  const put = (method, request) => call(method, { request }).result
  const note = new TextEncoder().encode('debian netinst verified\n')
  const item = put('putBytes', { data: note, options: { filename: 'note.txt', mime: 'text/plain', pin: true } })
  put('putBytes', { data: Uint8Array.of(1,2), options: { visibility: 'unencrypted' } })
  put('putBytes', { data: 42 })
  call('pins')
  const entries = [{ path: 'notes/note.txt', cid: { hash: item.cid.hash } },
    { path: 'README', data: Uint8Array.of(104,105), mime: 'text/plain' }]
  const tree = put('putTree', { entries, options: { visibility: 'unencrypted', pin: true } })
  call('list', { ref: tree.cid.nhash, options: { recursive: true } })
  for (const entries of [[], [{ path:'../x', data: note }], [{ path:'x' }], [{ path:'x', cid:{hash:'0'.repeat(64)} }]]) {
    put('putTree', { entries })
  }
  put('publishRoot', {})
  put('publishRoot', { cid:{hash:'0'.repeat(64)}, treeName:'x' })
  const published = put('publishRoot', { cid: tree.cid, treeName:'notes/2026', visibility:'unencrypted', relays:[web.MOCK_RELAY_URLS[0]] })
  call('read', { ref: published.ref + '/notes/note.txt' })
  const publicRoot = put('publishRoot', { cid: item.cid, treeName: 'public', content: 'Notes' })
  call('resolve', { ref: publicRoot.ref })
  const secret = put('publishRoot', { cid: tree.cid, treeName: 'shared', visibility: 'link-visible' })
  call('resolve', { ref: secret.ref.split('#')[0] })
  call('resolve', { ref: secret.ref })
  const privateRoot = put('publishRoot', { cid: item.cid, treeName: 'personal', visibility: 'private' })
  call('resolve', { ref: privateRoot.ref })
})

scenario('hashtree', { signedIn:false, capabilities:{maxReadBytes:2,maxWriteBytes:3} }, call => {
  call('capabilities')
  call('read', { ref: hash })
  call('putBytes', { request:{ data:Uint8Array.of(1,2,3,4) } })
  call('publishRoot', { request:{cid:{hash},treeName:'x'} })
})

scenario('hashtree', {}, (call, perform, mock) => {
  const advance = job => perform({ advance: job ?? null }, () => mock.advance(job))
  const fail = (id, error) => perform({ fail: id, error }, () => mock.failJob(id, error))
  const pick = call('pickFiles', { options:{ directory:true } }).result.fileSet
  const request = { runtimeFileSetId:pick.runtimeFileSetId, visibility:'unencrypted', pin:true, publish:{treeName:'mirror'} }
  const { jobId } = call('importFiles', { request }).ack
  call('importFiles', { request }, 'b')
  call('job', { jobId }, 'b')
  advance()
  advance(jobId)
  advance()
  call('job', { jobId })
  call('pins')
  call('resolve', { ref: 'htree://' + alice + '/mirror' })
  const download = call('exportFiles', { request:{ ref:root + '/SHA256SUMS', destination:'temporary' } }).ack
  call('cancel', { jobId:download.jobId })
  advance(download.jobId)
  call('exportFiles', { request:{ ref:'malformed' } })
  perform({ pick:'cancel' }, () => mock.setNextPick('cancel'))
  call('pickFiles')
  const file = call('pickFiles').result.fileSet
  const upload = call('importFiles', { request:{runtimeFileSetId:file.runtimeFileSetId} }).ack
  fail(upload.jobId)
  call('job', { jobId:upload.jobId })
  const directory = call('exportFiles', { request:{ref:root} }).ack
  fail(directory.jobId,'fetch-failed')
  fail(directory.jobId)
  call('exportFiles', { request:{ref:nhash} })
  advance()
  advance()
  perform({ destroy:'a' }, () => mock.onWindowDestroyed('a'))
  call('job', { jobId })
})

const output = new URL('../tests/web/objects.json', import.meta.url)
const json = JSON.stringify(vectors, (_, value) => {
  if (value instanceof ArrayBuffer) return [...new Uint8Array(value)]
  if (ArrayBuffer.isView(value)) return [...value]
  return value
}, 2) + '\n'
if (process.argv.includes('--check')) {
  if (readFileSync(output, 'utf8') !== json) throw new Error('Stale object fixtures')
} else writeFileSync(output, json)
