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

const output = new URL('../tests/web/objects.json', import.meta.url)
const json = JSON.stringify(vectors, (_, value) => {
  if (value instanceof ArrayBuffer) return [...new Uint8Array(value)]
  if (ArrayBuffer.isView(value)) return [...value]
  return value
}, 2) + '\n'
if (process.argv.includes('--check')) {
  if (readFileSync(output, 'utf8') !== json) throw new Error('Stale object fixtures')
} else writeFileSync(output, json)
