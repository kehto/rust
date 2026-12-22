// Capture exact replies, deliveries and host controls from the pinned Web build.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))

function snapshot(_, value) {
  if (value instanceof Map) return Object.fromEntries(value)
  if (value instanceof Set) return [...value]
  return value
}

const traces = []
function scenario(domain, options, run) {
  const service = web.MOCK_NAP_REGISTRY.find(row => row.domain === domain).create(options)
  const steps = []
  function perform(command, ...args) {
    const start = service.mock.sent.length
    let returned
    if (command === 'send') service.handleMessage(...args, () => {})
    else if (command === 'reset') service.mock.reset()
    else if (command === 'state') {
      const state = service.mock.state()
      returned = Object.fromEntries(args.map(key => [key, state[key]]))
    } else returned = service[command](...args)
    const sent = service.mock.sent.slice(start)
    // Freeze the captured state before the next operation mutates the mock.
    steps.push(JSON.stringify({ command, args, sent, returned }, snapshot))
  }
  function send(method, fields = {}, window = 'A') {
    perform('send', window, { type: domain + '.' + method, id: String(steps.length + 1), ...fields })
  }
  run(send, perform)
  traces.push('  {"domain":' + JSON.stringify(domain) + ',"options":' + JSON.stringify(options) +
    ',"steps":[\n    ' + steps.join(',\n    ') + '\n  ]}')
}

const [profile, notes, tracker] = web.MOCK_NAPPLETS
const alternate = { ...profile, id: 'catalog-profile-alt', dTag: 'profile-alt', title: '' }
const request = { archetype: 'profile', action: 'open', convention: 'napplet:profile/open' }
const handlerHint = { address: web.mockNappletAddress(alternate), relays: ['wss://relay-a.example.org'] }
const pubkey = web.MOCK_ACCOUNTS[1].pubkey
scenario('intent', { windows: { A: tracker.id } }, (send, host) => {
  send('handlers')
  send('available')
  send('available', { archetype: 'unknown' })
  send('available', { archetype: 'feed' })
  send('invoke', { request: { ...request, payload: { pubkey } }, sender: 'forged' })
  host('state', 'deliveries', 'windows', 'seen')
  host('onWindowDestroyed', 'A')
  host('bindWindow', 'B', profile.id)
  send('available', { archetype: 'profile' }, 'B')
  host('bindWindow', 'B', profile.id)
  host('bindWindow', 'B', profile.id)
  send('invoke', { request: { ...request, payload: null } }, 'C')
  host('state', 'deliveries', 'windows', 'seen')
  host('setDefault', 'feed', notes.id)
  host('setDefault', 'feed', null)
  host('reset')
  host('state', 'deliveries', 'windows', 'seen')
})

scenario('intent', { napplets: [profile, alternate] }, (send, host) => {
  function invoke(fields) { send('invoke', { request: { ...request, ...fields } }) }
  invoke({})
  invoke({ handler: alternate.id })
  invoke({ handlerHint })
  invoke({ handler: 'choose', handlerHint })
  host('setDefault', 'profile', alternate.id)
  invoke({ handler: 'default' })
  invoke({ behavior: { reuse: false, focus: true } })
  host('state', 'deliveries')
  invoke({ handler: tracker.id })
  invoke({ action: 'edit', convention: 'napplet:profile/edit' })
  invoke({ archetype: 'missing', convention: 'napplet:missing/open' })
  for (const bad of [
    { sender: 'forged' }, { handler: '' }, { convention: 'napplet:profile/open?pubkey=1' },
    { archetype: 'feed' }, { action: 'edit' }, { behavior: null }, { behavior: { reuse: 1 } },
    { behavior: { custom: true } }, { handlerHint: { address: 'invalid' } },
    { handlerHint: { ...handlerHint, relays: [1] } }
  ]) invoke(bad)
  send('invoke')
})

scenario('catalog', {}, (send, host) => {
  send('get')
  host('setDefault', 'profile', profile.id)
  host('setDefault', 'profile', null)
  host('state', 'requests', 'defaults')
})
scenario('catalog', { napplets: [profile, alternate] }, (send, host) => {
  send('get')
  host('setDefault', 'profile', alternate.id)
  send('get')
})
scenario('catalog', { unavailable: true }, (send, host) => {
  send('get')
  host('state', 'requests')
})
scenario('catalog', { napplets: [] }, send => send('get'))

const home = { convention: 'napplet:home' }
const bob = { convention: request.convention, payload: { pubkey }, title: 'Bob' }
const search = { convention: 'napplet:search', payload: { query: 'debian', kinds: [1, 30023] } }
scenario('navigation', {}, (send, host) => {
  function report(revision, location, mode) { send('report', { report: { revision, location, mode } }) }
  send('get')
  report(1, home)
  report(2, bob)
  host('back', 'A')
  host('back', 'A')
  report(2, bob)
  report(3, { ...home, title: 'Home' })
  host('forward', 'A')
  report(4, bob)
  host('forward', 'A')
  host('revisit', 'A', 'visit-2')
  host('revisit', 'A', 'visit-1')
  report(5, bob, 'replace')
  report(6, { ...bob, title: 'Bob!' }, 'push')
  host('back', 'A')
  report(7, home)
  report(8, search)
  host('revisit', 'A', 'visit-1')
  host('timeoutRevisit', 'A')
  host('view', 'A')
  host('back', 'A')
  report(9, null)
  report(10, home)
  send('get', {}, 'B')
  host('onWindowDestroyed', 'A')
  host('view', 'A')
})

scenario('navigation', { maxEntries: 2, maxLocationBytes: 240 }, (send, host) => {
  const reports = [
    null, {}, { revision: 1, location: home }, { revision: 2, location: null, mode: 'push' },
    { revision: 3, location: home, entries: [] }, { revision: 4, location: home, mode: 'back' },
    { revision: 5 }, { revision: 6, location: { convention: 'napplet:nope' } },
    { revision: 7, location: { ...home, payload: { hidden: true } } },
    { revision: 8, location: { ...home, custom: 1 } },
    { revision: 9, location: { convention: 'napplet:home?x=1' } },
    { revision: 10, location: { ...search, payload: [1] } },
    { revision: 11, location: { ...search, title: false } },
    { revision: 12, location: { ...home, title: 'x'.repeat(240) } },
    { revision: 12, location: home }, { revision: 3, location: bob },
    { revision: 1, location: bob }, { revision: 1, location: home },
    { revision: 13, location: bob }, { revision: 14, location: search }
  ]
  for (const report of reports) send('report', { report })
  host('view', 'A')
})

const body = '[\n' + traces.join(',\n') + '\n]\n'
const file = new URL('../tests/web/intents.json', import.meta.url)
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== body) throw new Error('Stale intent, catalog or navigation traces')
} else writeFileSync(file, body)
