// Regenerate from a built kehto/web checkout at cce65053597a0145130761c2a3689e3a4649d55d.
// node crates/nip/tests/auxiliary.mjs /path/to/web > crates/nip/tests/auxiliary.json
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const web = process.argv[2]
if (!web) throw new Error('Pass the path to a built kehto/web checkout')
const nip = await import(pathToFileURL(resolve(web, 'packages/nip/dist/index.js')))

// These parser fixtures follow packages/nip/src/{51,65,66}/index.test.ts. Their
// signatures are intentionally empty. Signature verification has its own tests.
function event(kind, pubkey, tags, content = '') {
  return { kind, pubkey, tags, content, created_at: 0, sig: '', id: '' }
}

const lists = [
  event(10000, 'author1', [['p', 'spammer1'], ['p', 'spammer2'], ['word', 'crypto'], ['t', 'nsfw']]),
  event(10003, 'author1', [['e', 'note1'], ['a', '30023:author:slug'], ['r', 'https://example.com']]),
  event(30000, 'author1', [
    ['d', 'close-friends'], ['title', 'Close Friends'], ['image', 'https://img.example/x.png'],
    ['description', 'people I trust'], ['p', 'friend1'], ['p', 'friend2'],
  ]),
  event(30030, 'author1', [['d', 'gnostr'], ['emoji', 'gleeful', 'https://cdn.example/gleeful.png']]),
  event(39999, 'author1', [['p', 'x'], ['d', 'whatever'], ['other', 'ignored']]),
  event(10000, 'author1', [['p', 'public1'], ['p'], []], 'CIPHERTEXT'),
]
const plaintext = JSON.stringify([['p', 'secret-mute'], ['word', 'hidden']])
const parsedLists = lists.map(input => {
  const parsed = nip.parseList(input)
  return { input, parsed, pubkeys: nip.getTagValues(parsed.publicItems, 'p') }
})
const decrypted = await nip.decryptPrivateItems(parsedLists.at(-1).parsed, async () => plaintext)

const relayLists = [
  event(10002, 'alice', [
    ['r', 'wss://shared.example'], ['r', 'wss://alice-write.example', 'write'],
    ['r', 'wss://alice-read.example', 'read'], ['r', 'wss://shared.example'],
    ['r'], ['r', ''], ['p', 'other'], [],
  ]),
  event(10002, 'bob', [
    ['r', 'wss://shared.example'], ['r', 'wss://bob-write.example', 'write'],
    ['r', 'wss://x.example', 'bogus'], ['r', 'wss://dup.example', 'read'],
    ['r', 'wss://dup.example', 'write'],
  ]),
]
const registry = nip.createNip65Registry()
const parsedRelays = relayLists.map(input => {
  const entries = registry.ingest(input)
  return { input, entries, read: nip.selectReadRelays(entries), write: nip.selectWriteRelays(entries) }
})
const authors = ['alice', 'nobody', 'bob', 'alice']

function monitorVectors() {
  const inputs = [
    [['d', 'wss://indexer.relay'], ['n', 'clearnet']],
    [['d', 'wss://relay-indexer.relay'], ['N', '65'], ['N', '66'], ['T', 'RelayIndexer'], ['k', '30166']],
    [['d', 'wss://indexer.relay'], ['N', '65'], ['N', '65'], ['T', 'Indexer'], ['k', '10002']],
    [['d', 'wss://search.relay'], ['x-kehto-role', 'profile-search'], ['n', '77']],
    [['d', 'wss://prefix.example'], ['N', '  +77notes'], ['N', '-3'], ['N', 'invalid'], ['N', ''], [''], [], ['', 'x']],
    [['d', 'wss://relay-indexer.relay'], ['N', '65'], ['t', 'relay_indexer']],
    [['d', 'wss://indexer.relay'], ['T', 'INDEXER'], ['k', '10002']],
    [['d', ''], ['d', 'wss://ignored.example']],
    [['N', '77']],
  ].map(tags => event(30166, 'monitor-pubkey-001', tags))
  const subscriptions = []
  let dispatch
  let closed = 0
  const pool = {
    subscribe(relays, filter, onEvent) {
      subscriptions.push({ relays, filter })
      dispatch = onEvent
      return () => { closed += 1 }
    },
  }
  const aggregator = nip.createNip66Aggregator({
    pool, bootstrap: ['wss://monitor.example.com'], networks: ['clearnet', 'tor'],
  })
  aggregator.start()
  aggregator.start()
  for (const input of inputs) dispatch(input)
  const reports = [...aggregator.getRelaySet()].map(url => {
    const { tags, values, supportedNips } = aggregator.getRelayAttributes(url)
    return {
      url, tags, supportedNips: [...supportedNips],
      values: Object.fromEntries([...values].map(([key, set]) => [key, [...set]])),
    }
  })
  const support = [65, 66, 77, -3].map(nip => ({ nip, relays: aggregator.getRelaysSupportingNip(nip) }))
  const groups = Object.fromEntries(Object.keys(nip.DEFAULT_RELAY_ATTRIBUTE_GROUPS)
    .map(name => [name, aggregator.getRelaysForAttributeGroup(name)]))
  const roles = aggregator.getRelaysMatchingAttributes([{ tag: 'x-kehto-role' }])
  aggregator.stop()
  aggregator.stop()
  const stopped = [...aggregator.getRelaySet()]
  aggregator.resync()
  const reset = [...aggregator.getRelaySet()]
  aggregator.stop()
  return {
    inputs, reports, support, groups, roles, stopped, reset, subscriptions, closed,
    defaults: nip.DEFAULT_RELAY_ATTRIBUTE_GROUPS,
  }
}

const fixtures = {
  nip51: {
    lists: nip.LIST_KINDS, sets: nip.SET_KINDS, itemTags: nip.ITEM_TAGS,
    cases: parsedLists, plaintext, decrypted,
  },
  nip65: {
    cases: parsedRelays, authors, read: registry.resolveReadRelays(authors),
    write: registry.resolveOutboxRelays(authors),
  },
  nip66: monitorVectors(),
}
process.stdout.write(JSON.stringify(fixtures, null, 2) + '\n')
