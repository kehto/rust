// Rebuild the static fixture inputs and independent wire vectors from @kehto/mocks.
// Run with a local, built kehto/web checkout. No network or SDK at runtime.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))
const check = process.argv.includes('--check')
const clock = { now: () => web.MOCK_EPOCH_SECONDS * 1000 }
const pins = JSON.parse(readFileSync(new URL('../../../protocols.lock.json', import.meta.url), 'utf8'))
if (pins.web !== revision) throw new Error('Review the web revision before updating captures')
const omitted = new Set(['class', 'class-1', 'class-2', 'connect', 'llm'])
const entries = web.MOCK_NAP_REGISTRY.filter(entry => !omitted.has(entry.domain))
const environment = web.createMockNapEnvironment({ clock })

function plain(_, value) {
  if (value instanceof Map) return Object.fromEntries(value)
  if (value instanceof Set) return [...value]
  if (ArrayBuffer.isView(value)) return Buffer.from(value).toString('base64')
  return value
}
function save(name, value) {
  const file = new URL('../' + name + '.json', import.meta.url)
  const data = JSON.stringify(value, plain, 2) + '\n'
  if (check) {
    if (readFileSync(file, 'utf8') !== data) throw new Error('Stale mock fixture ' + name)
  } else writeFileSync(file, data)
}

const registry = entries.map(({ domain, kind, spec }) => {
  const service = environment.services[domain]
  const routes = [...(service?.mock.routes ?? [])]
  // These two draft heads have advanced since the web package was released.
  const current = { ...spec }
  if (domain === 'worker') {
    current.sha = '597ce9932f3627d216ff43d1dfc716e1164094c5'
    routes.splice(routes.indexOf('worker.terminate'), 0, 'worker.send')
  }
  if (domain === 'keys') current.sha = 'f3292a15479a5a99520e89176abba51d6d9a9cef'
  const pin = pins.domains[domain]
  if (!pin?.commit.startsWith(current.sha) || (current.pr ?? null) !== pin.pr || current.path !== pin.path) {
    throw new Error('Review protocol drift for ' + domain)
  }
  current.sha = pin.commit
  return { domain, kind, spec: current, version: service?.descriptor.version,
    description: service?.descriptor.description, routes, pushes: Object.keys(service?.pushCapabilities ?? {}) }
})
const apiRows = web.DOMAIN_ENTRIES.filter(entry => !omitted.has(entry.domain))
for (const [i, row] of entries.entries()) {
  const name = row.domain.toUpperCase()
  if (row !== web[name + '_MOCK_ENTRY'] || row.spec !== web[name + '_SPEC_REF'] || apiRows[i] !== row) {
    throw new Error('Review public registry names for ' + row.domain)
  }
}
save('src/fixtures/registry', registry)
const constants = [
  'MOCK_ACCOUNTS', 'MOCK_RELAYS', 'MOCK_RELAY_URLS', 'MOCK_FALLBACK_RELAYS',
  'MOCK_THEMES', 'MOCK_LIST_SUPPORT', 'MOCK_CONFIG_SCHEMA', 'MOCK_CONFIG_VALUES',
  'MOCK_INC_TOPICS', 'MOCK_SERIAL_PORTS', 'MOCK_BLE_UUIDS', 'MOCK_WEBRTC_LOOPBACK_PUBKEY',
  'MOCK_GAMEPADS', 'MOCK_ROUTE', 'MOCK_MEDIA_PLAYLIST', 'MEDIA_SHELL_CONTROLS',
  'KEYS_RESERVED_COMBOS', 'LINUX_DISTROS', 'GIT_OPERATIONS', 'DEFAULT_GIT_IDENTITY',
  'ALL_FS_PERMISSIONS', 'DEFAULT_FS_LIMITS', 'DEFAULT_FS_ROOTS', 'TORRENT_CAPABILITIES',
  'NZB_DOWNLOADERS', 'DEFAULT_UPLOAD_RAILS', 'DEFAULT_RESOURCE_SCHEMES', 'MOCK_BLURHASH',
  'MOCK_CVM_ANNOUNCEMENT_KINDS', 'SYSTEM_SCOPE_NAMES', 'DEFAULT_BLOSSOM_SERVERS',
  'MOCK_BLE_DEVICE', 'MOCK_CAPTURE_INFO', 'MOCK_DISPLAYS', 'MOCK_SPAM_PUBKEY', 'MOCK_WORKER_LIMITS'
]
save('src/fixtures/constants', Object.fromEntries(constants.map(name => [name, web[name]])))
if (JSON.stringify([...web.MOCK_EVENTS, ...web.MOCK_LIST_EVENTS]) !== JSON.stringify(web.MOCK_STORE_EVENTS)) {
  throw new Error('Review event store initialization order')
}
save('src/fixtures/events', web.MOCK_EVENTS)
save('src/fixtures/list_events', web.MOCK_LIST_EVENTS)
const state = Object.fromEntries(registry.filter(entry => entry.version)
  .map(({ domain }) => [domain, environment.get(domain).mock.state()]))
// The Nostr store is shared via a Rust handle. Keep the initialized records only.
for (const domain of web.MOCK_SOCIAL_DOMAINS) delete state[domain].store
for (const domain of ['fs', 'blossom', 'git', 'hashtree']) {
  save('src/fixtures/' + domain, state[domain])
  delete state[domain]
}
save('src/fixtures/state', state)

// Host-only utilities have no registry route. Keep them separate from the
// wire corpus so they cannot accidentally advertise any protocol.
const origins = ['wss://events.example.org', 'https://files.example.org:2443', 'ws://[::1]:8080']
const loopback = web.createMockLoopbackNetwork(origins)
const connections = [
  'invalid', 'https://other.example.org/path', 'wss://EVENTS.example.org:443/feed',
  'https://files.example.org:2443/path', 'https://files.example.org', 'ws://[::1]:8080',
  'ws://events.example.org:443', 'data:text/plain,hello'
].map(url => {
  const result = loopback.open(url)
  if (!result.ok) return { url, error: result.error, origin: result.origin }
  const { socket } = result
  const frames = ['first', '猫', 'discard']
  for (const frame of frames) socket.send(frame)
  const received = [socket.receive(), socket.receive()]
  socket.close()
  socket.close()
  return { url, frames, received, sent: socket.sent, after: socket.send('late'),
    queued: socket.receive() ?? null, open: socket.isOpen }
})
const workerInputs = ['null', 'true', '25.7', '"猫"', '1e500', '[2, {"nested":[1,true]}]']
save('tests/web/host', {
  origins, connections, sockets: loopback.sockets.map(s => s.url),
  worker: workerInputs.map(input => ({ input, valid: web.isMockWorkerData(JSON.parse(input)) }))
})
const seed = { 'scope:two': '猫', 'scope:one': 'first', 'other:one': 'unrelated' }
const storage = web.createMockStatePersistence({ seed })
const prefix = 'scope:'
const keys = storage.keys(prefix)
const bytes = storage.calculateBytes(prefix, 'scope:one')
storage.remove('scope:one')
storage.set('scope:three', 'third')
const added = Object.fromEntries(storage.mock.state())
storage.clear(prefix)
const cleared = Object.fromEntries(storage.mock.state())
storage.mock.reset()
save('tests/web/storage', { seed: Object.entries(seed), keys, bytes, added, cleared, reset: Object.fromEntries(storage.mock.state()) })
const custom = web.defineMockService({
  domain: 'echo', version: '1.0.0', kind: 'extension', description: 'Echo a probe',
  initialState: (rng, options) => ({ initial: rng.hex(8), seed: options.seed }),
  onRegistered: (_, state) => { state.attached = true },
  onUnregistered: state => { state.attached = false },
  onCapabilityRevoked: (win, capability, state) => { state.revoked = [win, capability] },
  onWindowDestroyed: (win, state) => { state.closed = win },
  routes: {
    'echo.probe': ({ send, fail, rng }) => {
      send({ type: 'echo.raw', data: rng.hex(8) })
      fail('denied', { ok: false })
    }
  }
}, { seed: 11, clock })
const customStates = []
function snapshotCustom() { customStates.push(structuredClone(custom.mock.state())) }
snapshotCustom()
custom.onRegistered({})
snapshotCustom()
const direct = []
custom.handleMessage('one', { type: 'echo.probe', id: 'r' }, msg => direct.push(msg))
custom.onCapabilityRevoked('one', 'read')
snapshotCustom()
custom.onWindowDestroyed('one')
snapshotCustom()
custom.onUnregistered()
snapshotCustom()
const sent = structuredClone(custom.mock.sent)
custom.mock.reset()
snapshotCustom()
save('tests/web/custom', { states: customStates, direct, sent, descriptor: custom.descriptor })
const rng = web.createSeededRng(7)
save('tests/web/core', {
  mediaTorrentSpec: web.MEDIA_TORRENT_SPEC_REF,
  int: rng.int(37), fraction: rng.next(), hex: rng.hex(15), uuid: rng.uuid(),
  pick: rng.pick(['one', 'two', 'three']), hash: web.hashLabel('😺猫'),
  sha256: web.sha256Hex('😺猫'), byteLength: web.utf8ByteLength('😺猫'),
  catalog: web.searchLinuxDistros('debian 12').map(item => item.id),
  mock: web.buildMockEvent('example', { kind: 1, pubkey: web.mockPubkey('alice') })
})
const store = web.createMockNostrStore({ clock })
const events = store.query([{ kinds: [1], authors: ['3952'], '#t': ['linux'], limit: 1 }])
save('tests/web/store', {
  first: store.toResult(events[0]),
  signed: store.publish({ kind: 1, content: 'hello' }, web.mockPubkey('alice')),
  latest: store.latest(30000, web.mockPubkey('alice'), 'distro-maintainers')
})

// Record actual requests and direct deliveries. A manual scheduler keeps delayed
// activity separate from the reply stream captured at the call boundary.
function scenario(requests) {
  const scheduler = { schedule: () => () => {} }
  const env = web.createMockNapEnvironment({ clock, scheduler })
  return requests.map(([type, fields = {}, win = 'w1'], index) => {
    const input = { type, id: 'm' + index, ...fields }
    const replies = []
    env.get(type.split('.')[0]).handleMessage(win, input, value => replies.push(structuredClone(value)))
    return { win, input, replies }
  })
}
const note = { kind: 1, content: 'hello world', tags: [['t', 'fixture']] }
const alice = web.mockPubkey('alice')
const bob = web.mockPubkey('bob')
const id = web.mockEventId('note:alice:0')
const filters = [{ kinds: [1], limit: 1 }]
const subId = 'stream'
const relay = web.MOCK_RELAYS.primary
// A plan has no side effects. Compare cancellation and approved execution
// on the same service to catch any leaked subscriptions or state changes.
save('tests/web/relay_planning', [
  { type: 'relay.query', id: 'query', filters },
  { type: 'relay.subscribe', subId, filters: [{ ids: [id] }], relay },
  { type: 'relay.publish', id: 'publish', event: note },
  { type: 'relay.publishEncrypted', id: 'encrypted', recipient: bob, event: note }
].map(request => {
  const service = web.createMockRelayService({ clock })
  const plan = service.planRelayOperation('panel', request)
  const cancelled = []
  const approved = []
  service.executeRelayOperation('panel', request, plan, { aborted: true }, reply => cancelled.push(reply))
  service.executeRelayOperation('panel', request, plan, { aborted: false }, reply => approved.push(reply))
  return { request, plan, cancelled, approved }
}))

const workerId = 'w-' + web.createSeededRng(1).hex(8)
const track = web.MOCK_MEDIA_PLAYLIST[0]
const mediaSource = { url: track.url }
const torrentFile = { jobId: web.LINUX_DISTROS[0].id, fileIndex: 0 }
const shellSession = { owner: 'shell', sessionId: 'player', source: mediaSource, autoplay: true }
save('tests/web/requests', [
  scenario([
    ['notify.channel.register', { channelId: 'default', label: 'General' }],
    ['notify.send', { title: 'Bad', actions: 'go' }],
    ['notify.send', { title: 'Bad', actions: [{ label: 'Go' }] }],
    ['notify.badge', { count: 'not a number' }],
    ['media.session.create', { owner: 'napplet', sessionId: 12 }],
    ['keys.registerAction', { action: { id: 'keep', label: 'Keep' } }],
    ['keys.unregisterAction', { actionId: 'absent' }],
    ['relay.close', { subId: '' }],
    ['outbox.publish', { event: note, options: { toInboxes: [alice], toOutbox: false } }],
    ['config.registerSchema', {
      schema: { type: 'object', properties: { list: { type: 'array', items: { type: 'unknown' } } } }
    }]
  ]),
  scenario([
    ['system.naps'], ['system.services'], ['system.relays'], ['system.media'], ['system.eventCache'],
    ['system.nappletStorage'], ['system.nappletStorage', {}, 'w2'], ['system.scopes'],
    ...[...web.SYSTEM_SCOPE_NAMES, 'unknown', 42].map(name=>['system.scope',{name}])
  ]),
  scenario([
    ['media.session.create', shellSession], ['media.session.create', shellSession, 'w2'],
    ['media.session.update', { sessionId: 'player', metadata: { artist:'test' } }],
    ...['pause','play','play','volume','next','prev','seek','stop','unsupported'].map(action=>
      ['media.command',{ sessionId:'player', action, value:0.5 }]),
    ['media.command',{ sessionId:'player', action:'play' }, 'w2'],
    ['media.session.destroy',{ sessionId:'player' }], ['media.command',{ sessionId:'player',action:'play' }],
    ['media.session.create', {owner:'napplet', sessionId:'player', capabilities:['pause','play']}],
    ['media.session.create', {owner:'shell',source:{torrent:torrentFile},sessionId:'job'}],
    ['media.command', {sessionId:'job',action:'play'}], ['media.command', {sessionId:'job',action:'seek',value:45}],
    ['media.session.create', {owner:'shell',source:{blossomHash:'b'.repeat(64)},live:true}],
    ['media.session.create', {owner:'shell',source:{url:'https://example.org/song'},live:true}]
  ]),
  scenario([
    ['media.session.create'], ['media.session.create',{owner:'shell', sessionId:'bad id'}],
    ...[{}, {url:'http://example.org/song'}, {nostr:{}}, {blossomHash:'bad'}, {torrent:{}},
        {torrent:{...torrentFile,jobId:'missing'}},{torrent:{...torrentFile,fileIndex:3}},
        {torrent:torrentFile,url:track.url}].map(source=>['media.session.create',{owner:'shell',source}])
  ]),
  scenario([
    ['notify.permission.request'], ['notify.channel.register', { channelId: 'news', label: 'News', defaultPriority: 'high' }],
    ['notify.send', { channel: 'news', title: 'Update' }, 'w2'], ['notify.send', { channel: 'news', title: 'Update' }],
    ['notify.send', { title: 'Note', actions: [{ id: 'go', label: 'Go' }] }],
    ['notify.send', { title: 'Bad', actions: [{ id: 'x' }] }], ['notify.send', { title: '' }],
    ['notify.send', { title: 'Bad', priority: 'loud' }], ['notify.badge', { count: 1 }],
    ['notify.dismiss', { notificationId: 'shell-1' }, 'w2'], ['notify.dismiss', { notificationId: 'shell-1' }]
  ]),
  scenario([
    ['link.open', { url: 'https://kehto.example/', options: { label: 'Home' } }],
    ['link.open', { url: 'javascript:1' }], ['link.open', { url: 'file:///local' }],
    ['link.open', { url: 'relative/' }], ['link.open', { url: 'http://example.org/' }], ['link.open']
  ]),
  scenario([
    ['config.get'], ['config.subscribe'], ['config.openSettings'],
    ['config.registerSchema', { schema: web.MOCK_CONFIG_SCHEMA }], ['config.get'],
    ['config.registerSchema', { schema: web.MOCK_CONFIG_SCHEMA, version: 0 }],
    ['config.openSettings', { section: 'network' }], ['config.unsubscribe'],
    ['config.get', {}, 'w2'], ['config.registerSchema', { schema: null }],
    ...[{ type:'string', 'x-napplet-secret':true, default:'no' }, { type:'string', pattern:'x' },
      { type:'array', items:[{type:'string'}] }, { type:'array', items:{type:'object'} },
      { type:'object', properties:1 }, { type:'string', oneOf:[] }, 42, { $ref:'remote' }, { type:'bad' }]
      .map(field=>['config.registerSchema',{schema:{type:'object', properties:{field}}}]),
    ['config.registerSchema', { schema:{ type:'object', $version:-1 } }],
    ['config.registerSchema', { schema:{ type:'object', $schema:'bad' } }],
    ['config.registerSchema', { schema:{ type:'object' }, version:-1 }]
  ]),
  scenario([
    ['identity.getPublicKey'], ['identity.getProfile'], ['identity.getZaps'], ['identity.getBlocked'],
    ['identity.getRelays'], ['identity.getBadges'], ['identity.getMutes'], ['identity.getFollows'],
    ...['pins','pinned','mutes','interests','communities','emojis','bookmarks','bad'].map(listType =>
      ['identity.getList', { listType }]),
    ['theme.get'], ['count.query', { filters }], ['count.query', { filters: [{ kinds: [] }] }],
    ['count.query', { filters: [] }], ['count.query', { filters: [null] }],
    ['count.query', { filters: [{ since: -1 }] }], ['count.query', { filters: [{ extra: true }] }],
    ['count.query', { filters: [{ '#t': ['linux'], authors: [alice], ids: [id] }] }]
  ]),
  scenario([
    ['keys.registerAction', { action: { id: 'save', label: 'Save', defaultKey: 'ctrl+shift+s' } }],
    ['keys.registerAction', { action: { id: 'save', label: 'Save' } }],
    ['keys.registerAction', { action: { id: 'other', label: 'Open', defaultKey: 'Shift+Ctrl+S' } }],
    ['keys.registerAction', { action: { id: 'tab', label: 'Tab', defaultKey: 'Tab' } }],
    ['keys.registerAction', { action: { id: 'broken', label: 'Bad', defaultKey: 'Unknown+T' } }],
    ['keys.registerAction', { action: null }], ['keys.unregisterAction', { actionId: 'save' }],
    ['keys.forward', { key: 'f', code: 'KeyF', ctrl: true }]
  ]),
  scenario([
    ['worker.info'], ['worker.create', { source: 'echo' }], ['worker.post', { workerId, data: 'hello' }],
    ['worker.post', { workerId }, 'w2'], ['worker.terminate', { workerId }],
    ['worker.terminate', { workerId }], ['worker.post', { workerId, data: 'stale' }], ['worker.create'],
    ['worker.post']
  ]),
  scenario([
    ['relay.query', { filters }], ['relay.query', { filters: null }],
    ['relay.subscribe', { subId, filters: [{ ids: [id] }], relay }], ['relay.close', { subId }],
    ['relay.subscribe', { subId, filters: [] }], ['relay.publish', { event: note }],
    ['relay.publish', { event: web.MOCK_EVENTS[0] }], ['relay.publish'],
    ['relay.publishEncrypted', { event: note }], ['relay.publishEncrypted', { recipient: bob, encryption: 'x' }],
    ['relay.publishEncrypted', { recipient: bob, event: note }], ['relay.query', { filters: [{ '#t': ['fixture'] }] }],
    ['count.query', { filters }]
  ]),
  scenario([
    ['outbox.getEvent', { eventId: id }], ['outbox.getEvent', { eventId: id, options: { author: 'missing' } }],
    ['outbox.getEvent', { eventId: 'a'.repeat(64) }], ['outbox.getEvent'],
    ['outbox.query', { filters, options: { authors: ['missing'], limit: 1 } }], ['outbox.query'],
    ['outbox.subscribe', { filters, subId, options: { limit: 1 } }], ['outbox.close', { subId }],
    ['outbox.subscribe', { subId, filters: [] }], ['outbox.publish'],
    ['outbox.publish', { event: note, options: { toInboxes: [bob], relays: [relay, 'ws://localhost'] } }],
    ['outbox.publish', { event: note, options: { toInboxes: ['unknown'] } }],
    ['outbox.resolveRelays'], ['outbox.resolveRelays', { target: {} }],
    ['outbox.resolveRelays', { target: { authors: [alice], pubkey: bob, direction: 'write' } }],
    ['outbox.resolveRelays', { target: { authors: ['missing'] } }]
  ])
])

// Publish the same domain list as the Rust registry. The examples describe
// controls on the Rust side which are independent of the wire contract.
const controls = {
  ble: 'ble_notify, ble_disconnect',
  blossom: 'mock.state()["serverList"]',
  capture: 'capture_user_stop, capture_user_discard, capture_expire, capture_lose_device',
  catalog: 'set_default',
  common: 'sign_in, sign_out',
  config: 'commit',
  count: 'fail_next',
  cvm: 'emit_notification, emit_server_request',
  display: 'display_pixel_at',
  dm: 'receive_dm, set_available',
  fs: 'set_next_pick, read_file, write_file',
  gamepad: 'gamepad_press, gamepad_release, gamepad_set_axes, gamepad_set_focus',
  git: 'GitObjectStore, seed_distro_notes_repo',
  hashtree: 'advance_job, fail_job, set_next_pick',
  identity: 'sign_in, sign_out',
  inc: 'Runtime channel router',
  intent: 'bind_window, set_default',
  keys: 'press_key, rebind',
  link: 'mock.state()["records"]',
  lists: 'sign_in, sign_out',
  location: 'location_advance, location_set_visible, location_revoke',
  media: 'tick, command, retire, remove_torrent_job',
  motion: 'motion_emit_sample, motion_set_focus, motion_revoke',
  navigation: 'view, back, forward, revisit, timeout_revisit',
  notify: 'interact',
  nzb: 'advance',
  outbox: 'inject, close_subscription',
  pow: 'advance',
  relay: 'inject, close_subscription',
  resource: 'resolve',
  serial: 'serial_receive, serial_disconnect',
  shell: 'Host environment and readiness',
  soulseek: 'advance, set_read_authorization, set_account_state',
  storage: 'create_mock_state_persistence',
  system: 'set_error',
  theme: 'set_theme',
  torrent: 'advance',
  upload: 'advance_upload, fail_upload',
  value: 'approve_next, settle, fail_transfer',
  webrtc: 'webrtc_peer_answer, webrtc_peer_message, webrtc_peer_bytes, webrtc_peer_leave',
  worker: 'emit_message, crash'
}
const quote = s => '`' + s + '`'
const rows = registry.map(({ domain, kind, routes, spec }) => {
  const ref = (spec.pr ? 'PR ' + spec.pr : 'master') + ' @ ' + quote(spec.sha.slice(0, 9))
  const names = controls[domain]
  if (!names) throw new Error('Missing examples for ' + domain)
  const examples = kind === 'runtime-owned' ? names : names.split(', ').map(quote).join(', ')
  return '| ' + [quote(domain), kind, routes.length || '—', ref, examples].join(' | ') + ' |'
})
const table = [
  '<!-- domain-table:start -->',
  '| Domain | Kind | Routes | NAP revision | Controls or host component |',
  '| --- | --- | ---: | --- | --- |',
  ...rows, '<!-- domain-table:end -->'
].join('\n')
const readme = new URL('../README.md', import.meta.url)
const original = readFileSync(readme, 'utf8')
const updated = original.replace(/<!-- domain-table:start -->[\s\S]*?<!-- domain-table:end -->/, table)
if (!updated.includes(table)) throw new Error('Missing domain table markers')
if (check) {
  if (updated !== original) throw new Error('Stale domain table')
} else writeFileSync(readme, updated)
