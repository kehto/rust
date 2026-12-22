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
  return { domain, kind, spec: current, version: service?.descriptor.version,
    routes, pushes: Object.keys(service?.pushCapabilities ?? {}) }
})
save('src/fixtures/registry', registry)
const constants = [
  'MOCK_ACCOUNTS', 'MOCK_RELAYS', 'MOCK_RELAY_URLS', 'MOCK_FALLBACK_RELAYS',
  'MOCK_THEMES', 'MOCK_LIST_SUPPORT', 'MOCK_CONFIG_SCHEMA', 'MOCK_CONFIG_VALUES',
  'MOCK_INC_TOPICS', 'MOCK_SERIAL_PORTS', 'MOCK_BLE_UUIDS', 'MOCK_WEBRTC_LOOPBACK_PUBKEY',
  'MOCK_GAMEPADS', 'MOCK_ROUTE', 'MOCK_MEDIA_PLAYLIST', 'MEDIA_SHELL_CONTROLS',
  'KEYS_RESERVED_COMBOS', 'LINUX_DISTROS', 'GIT_OPERATIONS', 'DEFAULT_GIT_IDENTITY',
  'ALL_FS_PERMISSIONS', 'DEFAULT_FS_LIMITS', 'DEFAULT_FS_ROOTS', 'TORRENT_CAPABILITIES',
  'NZB_DOWNLOADERS', 'DEFAULT_UPLOAD_RAILS', 'DEFAULT_RESOURCE_SCHEMES', 'MOCK_BLURHASH',
  'MOCK_CVM_ANNOUNCEMENT_KINDS', 'SYSTEM_SCOPE_NAMES'
]
save('src/fixtures/constants', Object.fromEntries(constants.map(name => [name, web[name]])))
save('src/fixtures/events', web.MOCK_STORE_EVENTS)
const state = Object.fromEntries(registry.filter(entry => entry.version)
  .map(({ domain }) => [domain, environment.get(domain).mock.state()]))
// The Nostr store is shared via a Rust handle. Keep the initialized records only.
for (const domain of web.MOCK_SOCIAL_DOMAINS) delete state[domain].store
for (const domain of ['fs', 'blossom', 'git', 'hashtree']) {
  save('src/fixtures/' + domain, state[domain])
  delete state[domain]
}
save('src/fixtures/state', state)

const rng = web.createSeededRng(7)
save('tests/web/core', {
  int: rng.int(37), fraction: rng.next(), hex: rng.hex(15), uuid: rng.uuid(),
  pick: rng.pick(['one', 'two', 'three']), hash: web.hashLabel('😺猫'),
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
