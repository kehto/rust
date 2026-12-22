import { setImmediate } from 'node:timers/promises'

const getSigner = () => null

export function memoryStore() {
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

export function session(windowId, artifact) {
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

function harness(web, services, artifacts, grants) {
  const sent = []
  const runtime = web.createRuntime({
    sendToNapplet(windowId, message) { sent.push({ windowId, message }) },
    isDomainAllowed: (windowId, domain) => grants[windowId]?.includes(domain) === true,
    auth: { getSigner },
    statePersistence: memoryStore(),
    aclPersistence: { load: () => null, persist() {} },
    manifestPersistence: { load: () => null, persist() {} },
    services,
  })
  const steps = []
  function register(windowId, name) {
    runtime.sessionRegistry.register(windowId, session(windowId, artifacts[name]))
    steps.push({ register: windowId, artifact: name, domains: grants[windowId] })
  }
  async function observe(input) {
    await setImmediate()
    const deliveries = sent.splice(0)
    steps.push({ ...input, sent: deliveries })
    return deliveries[0]?.message
  }
  function dispatch(windowId, message) {
    runtime.handleMessage(windowId, message)
    return observe({ windowId, message })
  }
  function change(operation, capability) {
    const { dTag, artifactHash } = artifacts.named
    runtime.aclState[operation]('', dTag, artifactHash, capability)
    steps.push({ operation, capability })
  }
  return { runtime, steps, register, dispatch, change, observe }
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
  const handlers = {
    theme: services.createThemeService().handler,
    identity: services.createIdentityService({ getSigner }),
    config: services.createConfigService({ getValues: () => ({}) }).handler,
    notify: services.createNotifyService(),
  }
  const { runtime, steps, register, dispatch, change } = harness(web, handlers, artifacts, grants)
  register('main', 'named')
  register('view', 'named')
  register('root', 'root')
  for (const [windowId, message] of requests()) await dispatch(windowId, message)
  for (const operation of ['revoke', 'grant']) {
    change(operation, 'state:read')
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
  runtime.destroy()
  return { host, storageScope: steps }
}

// Compare registration both during a chord collision and after the original
// window closes. NAP-KEYS f3292a1 requires one owner even across windows.
export async function shortcutTrace(web, services, artifacts) {
  const keys = services.createKeysService()
  const grants = { editor: ['keys'], reader: ['keys'] }
  const { runtime, steps, register, dispatch } = harness(web, { keys }, artifacts, grants)
  register('editor', 'named')
  register('reader', 'root')
  const assign = (windowId, id, defaultKey) => dispatch(windowId, {
    type: 'keys.registerAction', id,
    action: { id: windowId + '.save', label: 'Save', defaultKey },
  })
  await assign('editor', 'first', 'Ctrl+S')
  await assign('reader', 'collision', 'control+s')
  runtime.destroyWindow('editor')
  steps.push({ unregister: 'editor' })
  await assign('reader', 'released', 'Ctrl+S')
  runtime.destroy()
  keys.destroy()
  return steps
}

// A public mutation is observable in other services. A private message has a
// separate delivery policy, even when both services have the same owner.
export async function socialTrace(web, mocks, artifacts) {
  const domains = ['common', 'count', 'dm', 'identity', 'lists', 'relay']
  const environment = mocks.createMockNapEnvironment({
    only: domains, clock: { now: () => mocks.MOCK_EPOCH_SECONDS * 1000 },
  })
  const grants = { writer: domains, reader: domains, hidden: ['identity'] }
  const { runtime, steps, register, dispatch, change, observe } =
    harness(web, environment.services, artifacts, grants)
  register('writer', 'named')
  register('reader', 'root')
  register('hidden', 'snapshot')
  const target = mocks.mockPubkey('parity-peer')
  const encoded = await dispatch('writer', {
    type: 'common.encodeNip19', id: 'encode', input: { type: 'npub', hex: target },
  })
  await dispatch('writer', { type: 'common.follow', id: 'follow', pubkeys: [encoded.value] })
  await dispatch('reader', { type: 'identity.getFollows', id: 'follows' })
  await dispatch('writer', {
    type: 'lists.add', id: 'mute', list: { kind: 10000 },
    items: [{ itemType: 'pubkey', value: target }],
  })
  await dispatch('reader', { type: 'identity.getMutes', id: 'mutes' })
  const query = id => dispatch('reader', { type: 'count.query', id, filters: [{ kinds: [7] }] })
  await query('before')
  const note = environment.store.events().find(event => event.kind === 1)
  await dispatch('writer', {
    type: 'common.react', id: 'react', targetEventId: note.id, reaction: '+',
  })
  await query('after')
  for (const windowId of Object.keys(grants)) {
    await dispatch(windowId, { type: 'dm.subscribe', id: windowId })
  }
  await dispatch('writer', {
    type: 'dm.send', id: 'send', recipients: [mocks.mockPubkey('bob')], content: 'hello',
  })
  function receive(content) {
    environment.get('dm').receive('bob', content)
    return observe({ receive: 'bob', content })
  }
  await receive('both')
  change('revoke', 'dm:read')
  await receive('one')
  change('grant', 'dm:read')
  await receive('still one')
  await dispatch('writer', { type: 'dm.subscribe', id: 'again' })
  runtime.destroyWindow('reader')
  steps.push({ unregister: 'reader' })
  register('reader', 'root')
  await receive('only the new subscription')
  runtime.destroy()
  return steps
}
