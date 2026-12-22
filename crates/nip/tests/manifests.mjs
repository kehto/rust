// Compare signed fixtures against @kehto/nip at cce65053597a0145130761c2a3689e3a4649d55d.
// npm package nostr-tools 2.23.3 generated the signatures with finalizeEvent.
// The fixture bytes include the trailing newline in named.html.
import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const web = process.argv[2]
if (!web) throw new Error('Pass the path to a built kehto/web checkout')
const nip = await import(pathToFileURL(resolve(web, 'packages/nip/dist/index.js')))
const file = name => new URL('./fixtures/' + name, import.meta.url)
const event = name => JSON.parse(readFileSync(file(name + '.json'), 'utf8'))
const html = readFileSync(file('named.html'))
const about = Buffer.from('About')
const fetchBlob = async hash => nip.verifyBlobHash(html, hash) ? html : about
const expected = {}

// Each fixture is signed over its original Unicode text and named.html digest.
for (const { name, event: input, web: accepted } of event('web-text')) {
  assert(nip.verifyManifestSignature(input), name)
  let fetched = false
  const result = nip.resolveNapplet({
    event: input,
    fetchBlob: async () => { fetched = true; return html },
  })
  if (accepted) assert.equal((await result).manifest.description, input.content, name)
  else await assert.rejects(result, { code: 'invalid-manifest' }, name)
  assert.equal(fetched, accepted, name)
}

for (const name of ['named', 'root', 'snapshot', 'legacy', 'alias']) {
  const input = event(name)
  assert(nip.verifyManifestSignature(input), name)
  const result = await nip.resolveNapplet({ event: input, fetchBlob })
  assert.equal(result.indexHtml, html.toString('utf8'))
  assert.equal(result.artifactHash, result.manifest.artifactHash)
  expected[name] = result.manifest
}

for (const [name, code] of [
  ['invalid', 'invalid-manifest'],
  ['missing', 'missing-index'],
  ['mismatch', 'aggregate-mismatch'],
]) {
  await assert.rejects(nip.resolveNapplet({ event: event(name), fetchBlob }), { code })
}
await assert.rejects(
  nip.resolveNapplet({ event: event('named'), fetchBlob: async () => about }),
  { code: 'blob-hash-mismatch' },
)
const tampered = { ...event('named'), content: 'altered' }
await assert.rejects(nip.resolveNapplet({ event: tampered, fetchBlob }), { code: 'invalid-signature' })

// The Web default replaces malformed input after verifying the original byte.
const malformed = await nip.resolveNapplet({
  event: event('badutf'),
  fetchBlob: async () => Uint8Array.of(0xff),
})
assert.equal(malformed.indexHtml, '\uFFFD')
assert.deepEqual(malformed.files.get('/index.html'), Uint8Array.of(0xff))

const records = new Map()
const cacheStorage = {
  async open() {
    return {
      async match(key) { return records.get(key)?.clone() },
      async put(key, response) { records.set(key, response.clone()) },
      async delete(key) { return records.delete(key) },
    }
  },
}
const cache = await nip.openNappletArtifactCache({
  cacheStorage, now: () => 1_000_000, baseUrl: 'https://cache.test/',
})
for (const name of ['legacy', 'named', 'root', 'snapshot', 'alias', 'title']) {
  await nip.resolveNapplet({ event: event(name), fetchBlob, cache })
}

// Compare the optional decoder and full cache management contract independently
// of the default resolver path, including the interaction of pinning and quota.
const bom = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), html])
const trace = []
const decoded = await nip.resolveNapplet({
  event: event('bom'),
  fetchBlob: async (hash, servers) => {
    trace.push({ hash, servers })
    return bom
  },
  textDecode(bytes) {
    trace.push({ bytes: Buffer.from(bytes).toString('hex') })
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes)
  },
})
assert.equal(decoded.indexHtml, html.toString('utf8'))

const policy = await nip.openNappletArtifactCache({
  cacheStorage, now: () => 1_000_000, baseUrl: 'https://policy.test/',
  storage: { estimate: async () => ({ quota: 5000 }) },
})
const named = event('named')
const verified = await nip.resolveNapplet({ event: named, fetchBlob })
const { dTag, aggregateHash } = verified
const address = { kind: named.kind, pubkey: named.pubkey, dTag }
policy.markAggregateActive(dTag, aggregateHash)
await policy.writeVerifiedResolution({ event: named, ...verified })
await policy.touchAggregate(dTag, aggregateHash, 1_000_001)
const touched = (await policy.snapshotIndex()).blobs[aggregateHash].lastAccessed
await policy.writeCoordinate({ ...address, aggregateHash, foregroundTtlMs: 0 })
const foreground = await policy.getCoordinate(address, { now: 1_000_001 })
const background = await policy.getCoordinate(address, { now: 1_000_001, background: true })
await policy.prune()
const pinned = await policy.readBlob(aggregateHash)
policy.releaseAggregateActive(dTag, aggregateHash)
await policy.prune()
const released = await policy.readBlob(aggregateHash)
const controls = {
  touched, foreground: foreground.fresh, background: background.fresh,
  pinned: pinned.length, released: released !== undefined,
  coordinate: await policy.getCoordinate(address, { now: 1_000_000 }),
}

for (const [filename, value] of [
  ['web-manifests.json', expected],
  ['web-cache.json', await cache.snapshotIndex()],
  ['web-options.json', { controls, trace, indexHtml: decoded.indexHtml }],
]) {
  const output = file(filename)
  const json = JSON.stringify(value, null, 2) + '\n'
  if (process.argv.includes('--write')) writeFileSync(output, json)
  else assert.deepEqual(JSON.parse(json), JSON.parse(readFileSync(output, 'utf8')))
}
