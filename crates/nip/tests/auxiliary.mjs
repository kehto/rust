// Regenerate from a built kehto/web checkout at cce65053597a0145130761c2a3689e3a4649d55d.
// node crates/nip/tests/auxiliary.mjs /path/to/web > crates/nip/tests/auxiliary.json
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const web = process.argv[2]
if (!web) throw new Error('Pass the path to a built kehto/web checkout')
const nip = await import(pathToFileURL(resolve(web, 'packages/nip/dist/index.js')))

// These parser fixtures follow packages/nip/src/{51,65,66,89}/index.test.ts. Their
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

function handlerVectors() {
  const infoKind = nip.HANDLER_INFORMATION_KIND
  const recommendationKind = nip.HANDLER_RECOMMENDATION_KIND
  const announcements = [
    event(infoKind, 'app-pubkey', [
      ['d', 'my-reader'], ['k', '1'], ['k', '30023'],
      ['web', 'https://app.example/e/<bech32>', 'nevent'],
      ['web', 'https://app.example/a/<bech32>', 'naddr'], ['ios', 'myapp://<raw>'],
    ], JSON.stringify({ name: 'My Reader', about: 'reads things' })),
    event(infoKind, 'app-pubkey', [['k', '1'], ['k', '1'], ['k', 'notakind'], ['k', '7']], 'not json{'),
    event(infoKind, 'app-pubkey', [
      ['k', ''], ['k', ' '], ['k', '0x10'], ['k', '0b111'], ['k', '0o11'],
      ['k', '1.1'], ['k', '1e3'], ['k', '0x-1'], ['k', '12xx'], ['k'], [],
      ['d', 'stale'], ['d'], ['web', ''], ['unknown', 'ignored'],
    ], '[1,2,3]'),
    // Shell example from NIP-5D PR 2303 at c56ab13d448b9995db58885813e9901569a96218.
    event(infoKind, 'app-pubkey', [
      ['d', '7d8a1f'], ['k', '35129'], ['k', '5129'],
      ['N', 'relay'], ['N', 'storage'], ['N', 'theme'],
      ['web', 'https://shell.example.com/open/<bech32>', 'naddr'],
      ['web', 'https://shell.example.com/open/<bech32>', 'nevent'],
    ], JSON.stringify({ name: 'Example Shell', picture: 'https://shell.example.com/icon.png' })),
  ]
  const recommendations = [
    event(recommendationKind, 'user-pubkey', [
      ['d', '1'], ['a', '31990:handler-pk:reader', 'wss://relay.example', 'web'], ['a', '31990:other-pk:viewer'],
    ]),
    event(recommendationKind, 'user-pubkey', [
      ['d', '30023'], ['a', '30023:someone:article'], ['a', '31990:handler:x'],
      ['a', '31990:handler:with:colon', '', ''], ['a', '31990::'], ['a', '31990:'], ['a'],
    ]),
    event(recommendationKind, 'user-pubkey', [['d', '1'], ['d', 'notakind']]),
    event(recommendationKind, 'user-pubkey', []),
  ]
  const templates = [
    ['https://app/e/<bech32>', { bech32: 'nevent1abc' }],
    ['myapp://<raw>', { raw: 'deadbeef' }],
    ['x/<bech32>/<raw>/<bech32>', { bech32: 'B', raw: 'R' }],
    ['n/<raw>/雪/<raw>', { raw: "30023:pk:雪$$-$&-$`-$'-$0-$" }],
    ['https://app/<bech32>', { raw: 'r' }], ['myapp://<raw>', { bech32: 'b' }],
    ['https://app/open', {}],
  ]
  return {
    infoKind, recommendationKind, platforms: nip.HANDLER_PLATFORMS,
    announcements: announcements.map(input => {
      const parsed = nip.parseHandlerInformation(input)
      return { input, parsed, handlesNote: nip.handlesKind(parsed, 1) }
    }),
    recommendations: recommendations.map(input => ({ input, parsed: nip.parseHandlerRecommendation(input) })),
    templates: templates.map(([target, values]) => ({ target, values, url: nip.buildHandlerUrl(target, values) })),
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
  nip89: handlerVectors(),
}
process.stdout.write(JSON.stringify(fixtures, null, 2) + '\n')
