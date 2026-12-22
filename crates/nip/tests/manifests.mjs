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
for (const [filename, value] of [
  ['web-manifests.json', expected],
  ['web-cache.json', await cache.snapshotIndex()],
]) {
  const output = file(filename)
  const json = JSON.stringify(value, null, 2) + '\n'
  if (process.argv.includes('--write')) writeFileSync(output, json)
  else assert.deepEqual(JSON.parse(json), JSON.parse(readFileSync(output, 'utf8')))
}
