// Rebuild the local fixture with the web reference's public Nostr signing API.
import { createHash } from 'node:crypto'
import { readFile, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'

const require = createRequire(resolve(process.argv[2], 'packages/nip/package.json'))
const { finalizeEvent, generateSecretKey } = require('nostr-tools/pure')
const bytes = await readFile(new URL('index.html', import.meta.url))
const hash = createHash('sha256').update(bytes).digest('hex')
const event = finalizeEvent({
  kind: 35129,
  created_at: Math.floor(Date.now() / 1000),
  content: 'A packing checklist for a day hike.',
  tags: [
    ['d', 'trail-kit'],
    ['title', 'Trail kit'],
    ['x', hash],
    ['O', 'shell'],
    ['O', 'theme'],
    ['O', 'storage']
  ]
}, generateSecretKey())

await writeFile(new URL('manifest.json', import.meta.url), JSON.stringify(event, null, 2) + '\n')
