import { setImmediate } from 'node:timers/promises'

function memoryStore() {
  const values = new Map()
  const keys = prefix => Array.from(values.keys()).filter(key => key.startsWith(prefix))
  return {
    keys,
    get: key => values.get(key) ?? null,
    set(key, value) { values.set(key, value); return true },
    remove(key) { values.delete(key) },
    clear(prefix) { for (const key of keys(prefix)) values.delete(key) },
    calculateBytes(prefix, skip) {
      return keys(prefix).filter(key => key !== prefix + skip)
        .reduce((n, key) => n + Buffer.byteLength(key + values.get(key)), 0)
    },
  }
}

function session(windowId, artifact) {
  return {
    windowId, dTag: artifact.dTag, aggregateHash: artifact.artifactHash, type: 'nip5d',
    provenance: 'nip-5d', pubkey: '', origin: '', instanceId: 'guid-' + windowId,
    registeredAt: 0,
    permissionPrincipal: {
      kind: 'verified', manifestKey: artifact.manifest.catalogId, artifactHash: artifact.artifactHash,
    },
  }
}

function requests() {
  const schema = {
    type: 'object',
    properties: {
      compact: { type: 'boolean', default: false },
      title: { type: 'string', default: 'Paper' },
    },
  }
  return [
    ['main', { type: 'theme.get', id: 'early' }],
    ['view', { type: 'theme.get', id: 'hidden' }],
    ['absent', { type: 'theme.get', id: 'absent' }],
    ['main', { type: 'theme.changed', theme: {} }],
    ['main', { type: 'theme.unknown', id: 'unknown' }],
    ['main', { type: 'storage.get.result', id: 'forged', value: 'ignored' }],
    ['main', { type: 'storage.get', id: 'first', key: 'name' }],
    ['main', { type: 'storage.set', id: 'shared', key: 'name', value: 'Kehto 🦀' }],
    ['view', { type: 'storage.get', id: 'also-shared', key: 'name', scope: 'shared' }],
    ['root', { type: 'storage.get', id: 'different', key: 'name' }],
    ['main', { type: 'storage.set', id: 'private', key: 'name', value: 'local', scope: 'instance' }],
    ['main', { type: 'storage.get', id: 'own', key: 'name', scope: 'instance' }],
    ['view', { type: 'storage.get', id: 'isolated', key: 'name', scope: 'instance' }],
    ['main', { type: 'storage.keys', id: 'keys' }],
    ['main', { type: 'storage.keys', id: 'instance-keys', scope: 'instance' }],
    ['main', { type: 'storage.keys', id: 'bad', scope: 'account' }],
    ['main', { type: 'storage.remove', id: 'remove', key: 'name' }],
    ['view', { type: 'storage.get', id: 'gone', key: 'name' }],
    ['main', { type: 'storage.get', id: 'still-local', key: 'name', scope: 'instance' }],
    ['main', { type: 'config.registerSchema', id: 'schema', version: 1, schema }],
    ['main', { type: 'config.get', id: 'get' }],
    ['main', { type: 'config.subscribe' }],
    ['main', { type: 'config.unsubscribe' }],
    ['main', { type: 'config.get', id: 'after-unsubscribe' }],
    ['main', { type: 'notify.permission.request', id: 'ask' }],
    ['main', { type: 'notify.badge', count: 2 }],
    ['main', { type: 'notify.dismiss', notificationId: 'none' }],
    ['main', { type: 'identity.changed', pubkey: '' }],
    ['main', { type: 'identity.getList', id: 'list', listType: 'people' }],
    ...['getPublicKey', 'getRelays', 'getProfile', 'getFollows', 'getZaps',
      'getMutes', 'getBlocked', 'getBadges'].map(action =>
      ['main', { type: 'identity.' + action, id: action }]),
    ['main', ['REQ', 'not-an-envelope']],
    ['main', {}],
    ['main', null],
    ['main', { type: 42 }],
    ['main', { type: 'storage' }],
  ]
}

// Capture the exact deliveries, including ignored messages and session cleanup.
// No shell.ready message is needed to exercise a granted domain.
export async function hostTrace(web, services, artifacts) {
  const grants = {
    main: ['relay', 'theme', 'storage', 'identity', 'config', 'notify'],
    view: ['relay', 'storage'],
    root: ['relay', 'storage'],
    snapshot: ['relay', 'storage'],
  }
  const sent = []
  const runtime = web.createRuntime({
    sendToNapplet(windowId, message) { sent.push({ windowId, message }) },
    isDomainAllowed: (windowId, domain) => grants[windowId]?.includes(domain) === true,
    auth: { getSigner: () => null },
    statePersistence: memoryStore(),
    aclPersistence: { load: () => null, persist() {} },
    manifestPersistence: { load: () => null, persist() {} },
    services: {
      theme: services.createThemeService().handler,
      identity: services.createIdentityService({ getSigner: () => null }),
      config: services.createConfigService({ getValues: () => ({}) }).handler,
      notify: services.createNotifyService(),
    },
  })
  const steps = []
  function register(windowId, name) {
    runtime.sessionRegistry.register(windowId, session(windowId, artifacts[name]))
    steps.push({ register: windowId, artifact: name, domains: grants[windowId] })
  }
  async function dispatch(windowId, message) {
    runtime.handleMessage(windowId, message)
    await setImmediate()
    steps.push({ windowId, message, sent: sent.splice(0) })
  }
  register('main', 'named')
  register('view', 'named')
  register('root', 'root')
  for (const [windowId, message] of requests()) await dispatch(windowId, message)
  const { dTag, artifactHash } = artifacts.named
  for (const operation of ['revoke', 'grant']) {
    runtime.aclState[operation]('', dTag, artifactHash, 'state:read')
    steps.push({ operation, capability: 'state:read' })
    await dispatch('main', { type: 'storage.get', id: operation, key: 'name', scope: 'instance' })
  }
  runtime.sessionRegistry.unregister('main')
  steps.push({ unregister: 'main' })
  await dispatch('main', { type: 'storage.keys', id: 'retired' })
  register('main', 'named')
  await dispatch('main', { type: 'storage.get', id: 'reopened', key: 'name', scope: 'instance' })
  // This trace records a known web difference separately. NAP-STORAGE
  // requires distinct manifest keys even with identical bytes and empty d tags.
  const host = steps.splice(0)
  register('snapshot', 'snapshot')
  await dispatch('root', { type: 'storage.set', id: 'root-set', key: 'mode', value: 'root' })
  await dispatch('snapshot', { type: 'storage.get', id: 'snapshot-read', key: 'mode' })
  return { host, storageScope: steps }
}
