// Run node crates/mocks/scripts/social.mjs <built-web-root> --write to refresh.
import { deepStrictEqual } from 'node:assert'
import { readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = resolve(process.argv[2])
const web = await import(pathToFileURL(resolve(root, 'packages/mocks/dist/index.js')))
const requireWeb = createRequire(resolve(root, 'package.json'))
const requireNostr = createRequire(requireWeb.resolve('nostr-tools/nip19'))
const { bech32 } = await import(pathToFileURL(requireNostr.resolve('@scure/base')))
const encoded = (prefix, bytes) =>
  bech32.encode(prefix, bech32.toWords(Uint8Array.from(bytes)), 5000)

const [alice, bob, carol, dave, erin, frank] = web.MOCK_ACCOUNTS.map(user => user.pubkey)
const note = web.createMockNostrStore().events().find(event => event.kind === 1).id
const unknown = web.mockPubkey('stranger')
const scenarios = []
const factories = {
  common: web.createMockCommonService,
  lists: web.createMockListsService,
  dm: web.createMockDmService,
}

function scenario(domain, options, run) {
  const clock = { now: () => web.MOCK_EPOCH_SECONDS * 1000 }
  const store = web.createMockNostrStore({ clock })
  const service = factories[domain]({ ...options, clock, store })
  const steps = []
  function dispatch(input, invoke) {
    const start = service.mock.sent.length
    const result = invoke()
    const sent = service.mock.sent.slice(start)
    steps.push(structuredClone({ ...input, result, sent }))
    return sent[0]?.message
  }
  function send(action, fields, windowId = 'a') {
    const message = { type: domain + '.' + action, id: String(steps.length), ...fields }
    return dispatch({ message, windowId }, () => {
      const start = service.mock.sent.length
      const direct = []
      service.handleMessage(windowId, message, reply => direct.push(reply))
      const addressed = service.mock.sent.slice(start).filter(row => row.windowId === windowId)
      deepStrictEqual(direct, addressed.map(row => row.message))
    })
  }
  function call(method, ...args) {
    return dispatch({ method, args }, () =>
      method === 'publish' ? store.publish(...args) : service[method](...args))
  }
  run(send, call)
  const { store: _, ...state } = service.mock.state()
  scenarios.push({ domain, options, steps, state })
}

scenario('common', {}, (send, call) => {
  const encode = input => send('encodeNip19', { input }).value
  const decode = value => send('decodeNip19', { value })
  const npub = encode({ type: 'npub', hex: erin })
  const profile = encode({ type: 'nprofile', pubkey: bob, relays: ['wss://hint.invalid'] })
  for (const input of [
    { type: 'note', hex: note }, { type: 'nrelay', relay: 'wss://hint.invalid' },
    { type: 'nevent', eventId: note }, { type: 'nevent', eventId: note, kind: 1, author: alice },
    { type: 'naddr', identifier: 'été', pubkey: bob, kind: 30000, relays: ['a', 'b'] },
    { type: 'nprofile', pubkey: alice, relays: Array(4).fill('🦀'.repeat(50)) },
  ]) decode(encode(input))
  for (const input of [
    null, { type: 'note', hex: '123' }, { type: 'nprofile' }, { type: 'npub' },
    { type: 'naddr', kind: -1 }, { type: 'naddr', identifier: 'a', kind: 1 },
    { type: 'nsec' }, { type: 'nrelay', relay: '' }, { type: 'nevent' },
    { type: 'nevent', eventId: note, author: 'invalid' },
  ]) encode(input)
  for (const value of [
    profile, npub, npub.toUpperCase(), npub.replace('n', 'N'), null, 'x'.repeat(5001),
    'nsec1', encoded('unknown', []), encoded('npub', [0]), encoded('nprofile', [0, 1, 0]),
    encoded('nevent', [0, 1, 0]), encoded('naddr', [0, 1, 0]), encoded('naddr', [0, 0, 1]),
    encoded('nprofile', [255, 1, 0, 0, 32, ...Buffer.from(alice, 'hex')]),
    encoded('nrelay', []),
  ]) decode(value)
  call('signOut')
  for (const target of [profile, npub, alice, unknown, null, 'bad']) send('getProfile', { target })
  for (const action of ['follows', 'follow', 'react', 'report']) send(action)
  call('signIn', 'alice')
  call('publish', { kind: 0, content: '[]' }, bob)
  send('getProfile', { target: bob })
  call('publish', { kind: 3, tags: [['z', 'keep'], ['p', bob]], content: 'preserve' }, alice)
  send('follows')
  for (const pubkeys of [[], [bob], ['npub1bad'], [npub, npub], [npub]]) send('follow', { pubkeys })
  send('follows')
  send('unfollow', { pubkeys: [npub] })
  for (const [reaction, customEmojiHref] of [
    ['+'], ['-', 'invalid'], ['👩‍🚒'], ['😀😃'], [':ok:'], [':party:', 'https://e.test/gif'],
    [':party:', ''], [':empty!:', 'a'], ['plain'], [false],
  ]) send('react', { targetEventId: note, reaction, customEmojiHref })
  send('react', { targetEventId: unknown, reaction: '+' })
  for (const target of [
    null, { type: 'event', id: unknown }, { type: 'event', id: note },
    { type: 'event', id: unknown, pubkey: bob }, { type: 'pubkey', pubkey: npub },
    { type: 'pubkey', pubkey: alice }, { type: 'pubkey', pubkey: 'invalid' },
  ]) send('report', { reason: 'spam', target, text: 'report' })
  send('report', { reason: 'unknown' })
  call('signIn', unknown)
  send('unfollow', { pubkeys: [npub] })
  send('follow', { pubkeys: [npub] })
})

scenario('lists', {}, (send, call) => {
  const item = { itemType: 'pubkey', value: bob, relay: 'wss://hint.invalid' }
  const list = { type: 'follow-sets', identifier: 'friends' }
  send('supported')
  call('signOut')
  send('add')
  call('signIn', 'alice')
  for (const list of [
    null, {}, { kind: 1, type: 'mute-list' }, { kind: '1' }, { type: 0 },
    { kind: 2 }, { type: 'unknown' }, { type: 'curation-sets' }, { type: 'follow-sets' },
  ]) send('add', { list, items: [item] })
  for (const bad of [
    null, {}, { itemType: 'word', value: 'x' }, { ...item, value: '' },
    { ...item, visibility: 'private' }, { ...item, visibility: 'else' },
    { ...item, marker: 'read' }, { ...item, relay: true },
  ]) send('add', { list, items: [item, bad] })
  send('add', { list, items: [] })
  send('remove', { list, items: [item] })
  send('add', { list, items: [item] })
  const options = { create: true, title: 'friends', description: 'test', image: 'image' }
  send('add', { list, items: [item, item], options })
  send('add', { list, items: [item] })
  send('remove', { list, items: [item, item] })
  send('remove', { list, items: [item] })
  const relayList = { type: 'read-write-relays' }
  const relay = { itemType: 'relay', value: 'wss://host.invalid' }
  for (const value of ['bad', 'ws://', 'wss://a b']) {
    send('add', { list: relayList, items: [{ ...relay, value }] })
  }
  for (const marker of ['read', 'write']) {
    send('add', { list: relayList, items: [relay] })
    send('remove', { list: relayList, items: [{ ...relay, marker }] })
    send('remove', { list: relayList, items: [{ ...relay, marker }] })
    send('remove', { list: relayList, items: [relay] })
    send('add', { list: relayList, items: [{ ...relay, marker }] })
    send('remove', { list: relayList, items: [{ ...relay, marker }] })
  }
  for (const row of web.MOCK_LIST_SUPPORT) {
    const list = { kind: row.kind, identifier: 'kit' }
    const items = row.supportedItemTypes.map(itemType => ({
      itemType, value: itemType === 'relay' ? relay.value : note,
    }))
    send('add', { list, items, options: { create: true } })
  }
  send('add', { list, items: [{ itemType: 5, value: 'bad' }] })
})

scenario('dm', { owner: 'bob', available: false, pageSize: 2 }, (send, call) => {
  send('status')
  for (const name of ['conversations', 'messages', 'send', 'subscribe', 'unsubscribe']) send(name)
  call('setAvailable', true)
  send('status')
  send('conversations')
  send('conversations', { cursor: '2' })
  send('messages', { conversationId: 'conv-alice' })
  send('messages', { conversationId: 'conv-alice', cursor: '2' })
  // The web mock parses decimal offsets and slices only the available history.
  for (const cursor of ['  +1tail', '\uFEFF2', '\u00852', '-0', '1'.repeat(32), '1'.repeat(340)]) {
    send('conversations', { cursor, limit: 1 })
  }
  for (const limit of [0.5, 1e40]) send('conversations', { limit })
})

scenario('dm', { seed: 9 }, (send, call) => {
  send('conversations')
  for (const fields of [{ limit: -1 }, { cursor: -1 }, { cursor: 'bad' }, { cursor: '-1' }, { limit: 0 }]) {
    send('conversations', fields)
  }
  const conversationId = 'conv-bob'
  for (const name of ['messages', 'subscribe']) {
    send(name, { conversationId: 0 })
    send(name, { conversationId: 'missing' })
  }
  const { subscriptionId } = send('subscribe', { conversationId })
  send('subscribe', {}, 'b')
  send('unsubscribe', { subscriptionId }, 'b')
  for (const fields of [
    { content: '' }, { conversationId: 1 }, { recipients: [] }, { recipients: ['alice'] },
    { recipients: [alice] }, { recipients: [unknown] }, { conversationId: 'missing' },
    { conversationId }, {}, { recipients: [erin] }, { recipients: [carol, dave] },
  ]) send('send', { content: 'hello', recipients: [bob], ...fields })
  call('receive', 'none', 'bad sender')
  call('receive', 'alice', 'self')
  call('receive', 'bob', 'bad thread', 'missing')
  call('receive', 'bob', 'welcome')
  call('receive', 'frank', 'new chat')
  call('receive', 'erin', 'hello team', 'conv-mirror-ops')
  send('messages', { conversationId, limit: 2 })
  send('conversations')
  send('unsubscribe', { subscriptionId })
  send('unsubscribe', { subscriptionId })
  call('onCapabilityRevoked', 'b', 'dm:write')
  call('receive', 'bob', 'still live')
  call('onCapabilityRevoked', 'b', 'dm:read')
  call('receive', 'bob', 'revoked')
  send('subscribe', {})
  call('onWindowDestroyed', 'a')
  call('receive', 'bob', 'closed')
})

const file = new URL('../tests/web/social.json', import.meta.url)
const json = JSON.stringify(scenarios, (_, value) =>
  value instanceof Map ? Object.fromEntries(value) : value, 2) + '\n'
if (process.argv.includes('--write')) writeFileSync(file, json)
else deepStrictEqual(JSON.parse(json), JSON.parse(readFileSync(file, 'utf8')))
