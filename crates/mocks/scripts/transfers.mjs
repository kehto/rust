// Capture sends and control results from the built, pinned @kehto/mocks package.
// Run with the path to the checkout and optionally --check.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))

function simulation() {
  let now = web.MOCK_EPOCH_SECONDS * 1000
  const queue = []
  const clock = { now: () => now }
  const scheduler = {
    schedule(ms, callback) {
      const job = { time: now + ms, callback }
      queue.push(job)
      return () => { job.cancelled = true }
    }
  }
  function advanceBy(ms) {
    const end = now + ms
    while (queue.length) {
      queue.sort((a, b) => a.time - b.time)
      if (queue[0].time > end) break
      const job = queue.shift()
      now = job.time
      if (!job.cancelled) job.callback()
    }
    now = end
  }
  // Rust owns its virtual clock. Reset the injected web clock along with it.
  const resetClock = () => { now = web.MOCK_EPOCH_SECONDS * 1000 }
  return { clock, scheduler, advanceBy, resetClock }
}

const cases = []
function scenario(domain, options, run) {
  const { clock, scheduler, advanceBy, resetClock } = simulation()
  const service = web.MOCK_NAP_REGISTRY.find(entry => entry.domain === domain)
    .create({ ...options, clock, scheduler })
  const steps = []
  function perform(command, ...args) {
    const start = service.mock.sent.length
    let returned
    switch (command) {
      case 'send': service.handleMessage(...args, () => {}); break
      case 'advanceBy': advanceBy(...args); break
      case 'reset': service.mock.reset(); resetClock(); break
      case 'snapshot': {
        const state = service.mock.state()
        returned = Object.fromEntries(args.map(key => [key, state[key]]))
        break
      }
      default: returned = service[command](...args)
    }
    const sent = service.mock.sent.slice(start)
    if (command === 'advance' && domain !== 'pow') returned = undefined
    steps.push(JSON.parse(JSON.stringify({ command, args, sent, returned }, (_, value) =>
      value instanceof Map ? Object.fromEntries(value) : value)))
    return sent.at(-1)?.message
  }
  const send = (method, fields = {}, window = 'A') =>
    perform('send', window, { type: domain + '.' + method, id: String(steps.length + 1), ...fields })
  run(send, perform)
  cases.push({ domain, options, steps })
}

const zap = {
  rail: 'zap', amountMsat: 21500, comment: 'Coffee ☕',
  target: { type: 'zap', eventId: '0123', pubkey: 'feff', address: '30000:feff:thanks', relays: ['wss://example.org', 1] }
}
const lnurl = { rail: 'lnurl', amountMsat: 101, target: { type: 'lnurl', lnurl: 'mock:test' } }
scenario('value', { settleMs: 200, latencyMs: 500 }, (send, control) => {
  send('send', { request: lnurl })
  control('advanceBy', 100)
  send('send', { request: lnurl }, 'B')
  control('advanceBy', 500)
  send('status', { transferId: 'value-1' })
  control('advanceBy', 500)
})
scenario('value', { settleMs: 1200, balanceSats: 80 }, (send, control) => {
  send('quote', { request: zap })
  send('quote', { request: lnurl })
  send('send', { request: zap })
  send('status', { transferId: 'value-1' }, 'B')
  send('status', { transferId: 'value-1' })
  control('advanceBy', 100)
  send('send', { request: lnurl }, 'B')
  send('send', { request: lnurl })
  control('advanceBy', 1100)
  control('failTransfer', 'value-2')
  control('failTransfer', 'value-2', 'already failed')
  control('advanceBy', 400)
  send('status', { transferId: 'value-1' })
  send('status', { transferId: 'value-2' }, 'B')
  control('snapshot', 'balanceMsat', 'timers', 'consentQueue')
  send('send', { request: lnurl })
  control('onWindowDestroyed', 'A')
  control('advanceBy', 1500)
  send('status', { transferId: 'value-4' })
  control('snapshot', 'balanceMsat', 'transfers')
  send('send', { request: { ...zap, target: { type: 'zap', address: '30000:feff:test' } } })
})
scenario('value', { autoApprove: false, balanceSats: 1, maxAmountMsat: 30000 }, (send, control) => {
  send('quote')
  send('send', { request: { ...zap, amountMsat: 0.1 } })
  send('quote', { request: { ...zap, rail: 'none' } })
  send('send', { request: { ...lnurl, amountMsat: 0 } })
  send('send', { request: { ...zap, target: { type: 'zap' } } })
  send('quote', { request: { ...lnurl, target: { type: 'lnurl', lnurl: '' } } })
  send('send', { request: lnurl })
  control('approveNext', true)
  control('approveNext', true)
  control('approveNext', false)
  send('send', { request: zap })
  send('send', { request: lnurl })
  send('send', { request: lnurl })
  control('settle', 'value-3')
  control('settle')
  control('snapshot', 'balanceMsat', 'consentQueue', 'transfers')
})
scenario('value', { rails: ['sample'] }, (send, control) => {
  const request = { rail: 'sample', amountMsat: 5, target: { type: 'demo' }, metadata: { unit: 'test' } }
  for (let i = 0; i < 10; i++) send('send', { request })
  control('failTransfer', 'value-1', 'invoice expired')
  control('settle')
})

const template = { kind: 1, content: 'hello', tags: [['nonce', 'old'], ['t', 'test']] }
const job = (jobId, target = 7, options = {}) => ({ jobId, target, template, options })
scenario('pow', { seed: 42, autoplay: true, tickMs: 100, latencyMs: 150 }, (send, control) => {
  send('mine', job('clock', 12))
  control('advanceBy', 250)
  send('job', { jobId: 'clock' })
  control('advanceBy', 150)
})
scenario('pow', { seed: 23, maxWorkers: 2, stepMs: 750 }, (send, control) => {
  send('mine', job('one', 7, { workers: 4, priority: 2 }))
  send('mineAndPublish', job('two', 4), 'B')
  send('mine', job('three', 24, { timeoutMs: 749 }))
  send('mine', job('four', 9))
  control('snapshot', 'jobs', 'order', 'minerPaused')
  send('queue')
  send('hashrate')
  send('hashrate', {}, 'B')
  send('job', { jobId: 'two' }, 'B')
  send('job', { jobId: 'two' })
  send('pause', { jobId: 'two' })
  send('cancel', { jobId: 'two' })
  control('advance', 1)
  send('job', { jobId: 'one' })
  send('pause', { jobId: 'one' })
  send('resume', { jobId: 'one' })
  send('cancel', { jobId: 'four' })
  send('cancel', { jobId: 'four' })
  send('pause')
  send('mine', job('five', 8))
  send('pause', { jobId: 'five' })
  control('advance', 1)
  send('queue')
  send('resume')
  control('advance', 3)
  send('queue')
  control('onCapabilityRevoked', 'A', 'pow')
  send('job', { jobId: 'one' })
  control('advance', 1)
})
scenario('pow', { denyPublish: true, autoplay: true, tickMs: 500, maxTarget: 256, bitsPerStep: 128 }, (send, control) => {
  send('mineAndPublish', job('a', 256))
  send('mine', { ...job('b'), template: { kind: 1, created_at: 5, content: '' } }, 'B')
  control('advanceBy', 1000)
  send('queue', {}, 'B')
  control('advanceBy', 600)
  send('mine', job('bye', 16))
  send('mine', job('survivor', 5), 'B')
  control('onWindowDestroyed', 'A')
  control('advanceBy', 500)
  control('reset')
  send('mineAndPublish', job('a', 256))
  control('advance', 2)
})
scenario('pow', {}, (send, control) => {
  send('mine', {})
  send('mine', { ...job('x'), template: { kind: 1, content: '', tags: true } })
  send('mine', { ...job('x'), template: { kind: 1, content: '', created_at: -1 } })
  send('mine', job('x', 33))
  send('mine', job('x'))
  send('mine', job('x'))
  send('resume', { jobId: 'x' })
  send('mine', job('y'))
  send('pause', { jobId: 'y' })
  send('pause', { jobId: 'x' })
  send('resume')
  control('advance', 8)
})

const image = web.LINUX_DISTROS[0]
const nzbUrl = { kind: 'url', url: web.mockNzbUrl(image) }
const nzbBytes = { kind: 'bytes', dataBase64: Buffer.from(web.mockNzbDocument(image)).toString('base64') }
const addNzb = { downloaderId: 'native', operationKey: 'admit', source: nzbUrl, categoryId: 'iso' }
const nzbAction = (action, operationKey, jobId = 'job-1') => ({ request: { action, operationKey, jobId } })
const nzbRead = { jobId: 'job-1', fileId: 'job-1.f1', offset: 63, length: 5 }
scenario('nzb', { autoplay: true, tickMs: 200 }, (send, control) => {
  send('downloaders')
  send('add', { request: addNzb })
  send('add', { request: { ...addNzb, operationKey: 'paused', startPaused: true, name: 'install' } })
  control('snapshot', 'jobs', 'nextJob')
  send('files', { request: { jobId: 'job-1' } })
  send('jobs', { request: { downloaderId: 'native', limit: 1 } })
  send('jobs', { request: { downloaderId: 'native', limit: 1, after: 'job-1' } })
  control('advanceBy', 200)
  send('status', { jobId: 'job-1' })
  control('advanceBy', 200)
  send('control', nzbAction('pause', 'pause'))
  send('control', nzbAction('resume', 'resume'))
  send('control', nzbAction('pause', 'pause'))
  send('control', nzbAction('pause', 'resume'))
  send('status', { jobId: 'job-1' })
  control('advanceBy', 600)
  send('status', { jobId: 'job-1' })
  control('advanceBy', 200)
  send('status', { jobId: 'job-1' })
  control('advanceBy', 200)
  control('onWindowDestroyed', 'A')
  send('status', { jobId: 'job-1' }, 'B')
  send('status', { jobId: 'job-1' })
  send('files', { request: { jobId: 'job-1' } })
  send('files', { request: { jobId: 'job-1', after: 'job-1.f1' } })
  for (const fields of [
    {}, { offset: 0, length: 6 }, { fileId: 'job-1.f2', offset: 0, length: 128 },
    { offset: image.sizeBytes }, { offset: image.sizeBytes + 1 }, { length: 65537 },
    { fileId: 'unknown' }, { offset: -1 }, { length: 0 }, { length: 1.5 }
  ]) send('read', { request: { ...nzbRead, ...fields } })
  send('control', nzbAction('resume', 'other', 'job-2'))
  send('control', nzbAction('forget', 'forget'))
  send('status', { jobId: 'job-1' })
  send('add', { request: addNzb })
})
scenario('nzb', { deleteAuthorized: false }, (send, control) => {
  send('add', { request: addNzb })
  send('control', nzbAction('resume', 'resume'))
  send('control', nzbAction('retry', 'retry'))
  send('control', nzbAction('cancel', 'stop'))
  send('files', { request: { jobId: 'job-1' } })
  send('control', nzbAction('delete', 'erase'))
  send('control', nzbAction('retry', 'run'))
  control('advance', 10)
  send('status', { jobId: 'job-1' })
  send('add', { request: { ...addNzb, name: 'changed' } })
  send('add', { request: { downloaderId: 'remote', operationKey: 'r', source: nzbBytes } })
  send('files', { request: { jobId: 'job-2' } })
  send('control', nzbAction('cancel', 'c', 'job-2'))
  send('control', nzbAction('pause', 'p', 'job-2'))
  send('control', nzbAction('resume', 'r2', 'job-2'))
})
scenario('nzb', {}, send => {
  send('add')
  for (const fields of [
    { operationKey: '' }, { downloaderId: 'missing' }, { downloaderId: 'remote' },
    { categoryId: 'missing' }, { name: '' }, { priority: 'highest' }, { startPaused: 1 },
    { unknown: true }, { source: null }, { source: { kind: 'url', url: 'bad URL' } },
    { source: { kind: 'url', url: 'http://example.org' } },
    { source: { kind: 'url', url: 'https://user@example.org' } },
    { source: { ...nzbBytes, url: 'https://example.org' } },
    { source: { kind: 'bytes', dataBase64: 'abc??' } },
    { source: { kind: 'bytes', dataBase64: 'PG5vdGUvPg==' } },
    { source: { kind: 'url', url: 'https://indexer.example.org/missing' } },
    { source: { kind: 'url', url: 'https://indexer.example.org/missing' } }
  ]) send('add', { request: { ...addNzb, ...fields } })
  send('add', { request: { downloaderId: 'remote', operationKey: 'x', source: nzbUrl } })
  for (const fields of [{ limit: 0 }, { after: 2 }, { limit: 101 }, { extra: 'x' }]) {
    send('jobs', { request: { downloaderId: 'native', ...fields } })
  }
  send('control', nzbAction('invalid', 'a'))
  send('control', nzbAction('pause', 'a'))
  send('control', nzbAction('pause', ''))
  send('control')
  send('jobs', { request: { downloaderId: 'missing' } })
  send('files')
  send('read')
  send('read', { request: nzbRead })
  send('add', { request: { ...addNzb, operationKey: 'priority', priority: 'low' } })
  send('read', { request: nzbRead })
})

const search = { request: { text: '.iso' } }
const transfer = { transferId: 't1' }
scenario('soulseek', { autoplay: true, batchSize: 2, readsAuthorized: false }, (send, control) => {
  send('info')
  send('search', search)
  send('browse', { username: image.sharedBy })
  send('browse', { username: 'unknown-peer' })
  send('search', { request: { text: 'debian', username: image.sharedBy } })
  send('search', search)
  send('results', { queryId: 's1' })
  control('advanceBy', 250)
  send('results', { queryId: 's1', after: 1, limit: 1 })
  send('results', { queryId: 'b2' })
  send('results', { queryId: 'b3' })
  send('results', { queryId: 's4' })
  send('results', { queryId: 's1' }, 'B')
  send('results', { queryId: 's1', after: 10 })
  send('results', { queryId: 's1', limit: 0 })
  send('download', { fileId: 'f1' }, 'B')
  send('download', { fileId: 'f1' })
  send('download', { fileId: 'f1' })
  send('download', { fileId: 'f2' })
  send('stop', { queryId: 's1' })
  send('stop', { queryId: 's1' })
  control('snapshot', 'transfers', 'queries')
  send('status', transfer, 'B')
  send('save', transfer)
  send('read', { ...transfer, offset: '0', length: 1 })
  control('advanceBy', 250)
  send('status', transfer)
  send('pause', transfer)
  send('pause', transfer)
  control('setAccountState', 'offline')
  send('resume', transfer)
  send('download', { fileId: 'f9' })
  control('setAccountState', 'online')
  send('resume', transfer)
  send('resume', transfer)
  send('cancel', { transferId: 't2' })
  send('resume', { transferId: 't2' })
  send('transfers')
  send('release', { kind: 'query', handle: 's1' })
  send('release', { kind: 'query', handle: 's1' })
  send('download', { fileId: 'f1' })
  control('advanceBy', 1000)
  send('transfers')
  send('save', transfer)
  send('read', { ...transfer, offset: '0', length: 10 })
  control('setReadAuthorization', true)
  for (const [offset, length] of [
    ['0', 10], ['62', 8], [String(image.sizeBytes), 1], [String(image.sizeBytes + 1), 1],
    [String(image.sizeBytes - 2), 10], ['00', 1], [5, 1], ['0', 65537]
  ]) send('read', { ...transfer, offset, length })
  send('cancel', transfer)
  send('pause', transfer)
  send('release', { kind: 'transfer', handle: 't1' }, 'B')
  send('release', { kind: 'transfer', handle: 't1' })
  control('onCapabilityRevoked', 'A', 'soulseek')
  send('transfers')
  send('results', { queryId: 'b2' })
})
scenario('soulseek', { maxResults: 2, accountState: 'offline' }, (send, control) => {
  send('info')
  send('search', search)
  control('setAccountState', 'online')
  send('search', search)
  control('advance', 2)
  send('results', { queryId: 's1' })
  control('onWindowDestroyed', 'A')
  send('results', { queryId: 's1' })
  send('release', { kind: 'file', handle: 'f1' })
  send('browse', { username: '' })
  send('search', { request: { text: ' ' } })
  send('search', { request: { text: 'okay', username: '' } })
  send('search', { request: { text: 'okay', invalid: true } })
})
scenario('soulseek', { canSave: false }, (send, control) => {
  send('search', search)
  send('search', search)
  control('advance', 3)
  for (let index = 1; index <= 9; index++) send('download', { fileId: 'f' + index })
  send('save', transfer)
  send('release', { kind: 'transfer', handle: 't2' })
  send('download', { fileId: 'f2' })
  send('release', { kind: 'transfer', handle: 't3' })
  send('download', { fileId: 'f3' })
  send('transfers')
  control('onWindowDestroyed', 'A')
  send('transfers')
})

const magnet = { sourceType: 'magnet', magnet: image.magnet }
const knownHash = { sourceType: 'infohash', hashes: { v1: image.infoHash } }
const fileSet = { sourceType: 'runtime-file-set', runtimeFileSetId: 'fs-1' }
const torrent = { jobId: 'tor-1' }
const torrentFile = { ...torrent, fileIndex: 0 }
const range = { ...torrentFile, offset: 62, length: 10 }
const addTorrent = (options = {}, source = magnet) => ({ request: { options, source } })
const update = (expectedRevision, patch) => ({ request: { ...torrent, expectedRevision, patch } })
scenario('torrent', { seed: 33 }, (send, control) => {
  send('capabilities')
  send('add', addTorrent({ mode: 'download-and-seed', storage: 'persistent', retention: 'persistent' }))
  control('snapshot', 'jobs', 'nextJob')
  send('add', { request: { ...torrent, source: magnet } })
  send('jobs')
  send('jobs', {}, 'B')
  send('files', torrent)
  send('status', torrent)
  send('metadata', torrent)
  send('read', { request: range })
  send('saveFile', torrentFile)
  control('advance', 1)
  send('metadata', torrent)
  const exported = send('exportMetainfo', torrent)
  send('add', addTorrent({ startPaused: true }, { sourceType: 'metainfo', metainfo: exported.result.dataBase64 }))
  send('jobs', { filter: { states: ['paused'] } })
  send('remove', { jobId: 'tor-2' })
  send('update', update(0, { uploadLimitBytesPerSecond: 500000 }))
  send('update', update(0, { trackers: [] }))
  send('update', update(1, { uploadLimitBytesPerSecond: 500000 }))
  send('update', update(1, { trackers: [], webSeeds: [] }))
  send('files', torrent)
  control('advance', 1)
  send('read', { request: range })
  send('read', { request: { ...range, offset: image.sizeBytes / 4 } })
  send('pause', torrent)
  send('pause', torrent)
  send('read', { request: { ...range, offset: image.sizeBytes / 4, waitMs: 2000 } })
  send('read', { request: range })
  send('selectFiles', { ...torrent, selection: { indexes: [], priority: 2 } })
  send('files', torrent)
  send('read', { request: range })
  send('selectFiles', { ...torrent, selection: { paths: [image.fileName] } })
  send('resume', torrent)
  send('resume', torrent)
  control('advance', 4)
  send('status', torrent)
  send('files', torrent)
  send('openFile', torrentFile)
  send('saveFile', torrentFile)
  send('read', { request: { ...range, offset: image.sizeBytes - 3 } })
  send('update', update(2, { seedAfterComplete: false }))
  send('update', update(3, { seedAfterComplete: true }))
  send('pause', torrent)
  send('update', update(4, { seedAfterComplete: false }))
  send('resume', torrent)
  control('onWindowDestroyed', 'A')
  send('jobs')
  send('status', torrent)
  send('remove', { ...torrent, options: { deleteData: true } })
  send('remove', torrent)
})
scenario('torrent', { autoplay: true, stepMs: 1000, tickMs: 100 }, (send, control) => {
  send('add', addTorrent({ transport: 'webtorrent', startPaused: true, trackers: [], webSeeds: [] }, knownHash))
  send('resume', torrent)
  control('advanceBy', 100)
  const pending = (id, offset, waitMs) => send('read', { id, request: { ...range, offset, waitMs } })
  pending('b', 0, 1000)
  pending('a', 450000000, 500)
  pending('z', 440000000, 2500)
  pending('wait', 470000000, 2000)
  pending('overflow', 460000000, 2000)
  control('snapshot', 'pendingReads')
  send('cancel', { requestId: 'wait' }, 'B')
  send('cancel', { requestId: 'wait' })
  send('cancel', { requestId: 'wait' })
  control('advanceBy', 100)
  control('onCapabilityRevoked', 'A', 'torrent')
  send('status', torrent)
  control('advanceBy', 100)
  send('resume', torrent)
  pending('left', 570000000, 2000)
  send('remove', torrent)
  control('advanceBy', 500)
  send('add', addTorrent({ mode: 'download' }))
  control('advanceBy', 500)
  send('jobs')
})
scenario('torrent', {}, (send, control) => {
  send('pickFiles')
  send('add', addTorrent({ mode: 'seed' }, fileSet), 'B')
  send('add', addTorrent({}, fileSet))
  send('add', addTorrent({ mode: 'seed', createFormat: 'v2' }, fileSet))
  send('add', addTorrent({ mode: 'seed', createFormat: 'v1' }, fileSet))
  send('metadata', torrent)
  send('selectFiles', { ...torrent, selection: { indexes: [0] } })
  send('update', update(0, { seedAfterComplete: false }))
  send('add', addTorrent({}, { sourceType: 'infohash', hashes: { v1: '0'.repeat(40) } }), 'B')
  send('status', { jobId: 'tor-2' }, 'B')
  control('advance', 1)
  send('status', { jobId: 'tor-2' }, 'B')
  control('onWindowDestroyed', 'A')
  send('add', addTorrent({ mode: 'seed' }, fileSet))
  send('status', torrent)
  send('saveFile', torrentFile)
  send('pickFiles')
})
scenario('torrent', {}, (send, control) => {
  send('add')
  for (const source of [
    null, {}, { sourceType: 'other' }, { ...knownHash, magnet: image.magnet }, { sourceType: 'infohash' },
    { sourceType: 'magnet', magnet: 'bad' }, { sourceType: 'magnet', magnet: 'magnet:?xt=no' },
    { sourceType: 'infohash', hashes: {} }, { sourceType: 'infohash', hashes: { v1: 'wrong' } },
    { sourceType: 'infohash', hashes: { v2: 'aa' } }, { sourceType: 'infohash', hashes: { v2: 'ab'.repeat(32) } },
    { sourceType: 'metainfo', metainfo: '?' }, { sourceType: 'metainfo', metainfo: 'YQ==' },
    { sourceType: 'runtime-file-set', runtimeFileSetId: 2 }
  ]) send('add', addTorrent({}, source))
  for (const options of [{ mode: 'type' }, { transport: 'unknown' }, { retention: 'bad' }, { seedAfterComplete: true }]) {
    send('add', addTorrent(options))
  }
  send('add', addTorrent())
  control('advance', 1)
  for (const selection of [null, { indexes: [2] }, { paths: ['other'] }, { paths: [2] }, { indexes: [0] }, {}]) {
    send('selectFiles', { ...torrent, selection })
  }
  send('saveFile', { ...torrent, fileIndex: 2 })
  for (const item of [
    { length: 0 }, { length: 65537 }, { offset: -1 }, { fileIndex: 1 }, { fileIndex: null },
    { offset: image.sizeBytes + 1 }, { waitMs: 5001 }, { waitMs: '1' }
  ]) send('read', { request: { ...range, ...item } })
  send('read', { id: undefined, request: { ...range, waitMs: 1000 } })
  for (const patch of [
    {}, null, { dht: false }, { downloadLimitBytesPerSecond: -1 }, { trackers: [1] },
    { webSeeds: 'wrong' }, { seedAfterComplete: 'true' }
  ]) send('update', update(0, patch))
  send('update', update(0, { trackers: [], seedAfterComplete: true }))
  send('jobs', { filter: { modes: ['seed'] } })
  control('advance', 4)
  send('pause', torrent)
})

const lines = cases.map(({ domain, options, steps }) =>
  '  {"domain":' + JSON.stringify(domain) + ',"options":' + JSON.stringify(options) + ',"steps":[\n' +
  steps.map(step => '    ' + JSON.stringify(step)).join(',\n') + '\n  ]}')
const data = '[\n' + lines.join(',\n') + '\n]\n'
const file = new URL('../tests/web/transfers.json', import.meta.url)
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== data) throw new Error('Stale transfer traces')
} else writeFileSync(file, data)
