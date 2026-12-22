// Run with the path to a built checkout of kehto/web. Commit cce65053 is the reference.
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = process.argv[2]
if (!root) throw new Error('Provide the path to the built kehto/web checkout')
const api = await import(pathToFileURL(resolve(root, 'packages/firewall/dist/index.js')))

// These catalog, artifact and endpoint values are from permissions.test.ts.
const publisher = '79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798'
const artifactHash = '186ea5fd14e88fd1ac49351759e7ab906fa94892002b60bf7f5a428f28ca1c99'
const principal = { kind: 'verified', manifestKey: 'nip5d:35129:' + publisher + ':my-napplet', artifactHash }
const other = { kind: 'development', target: 'http://localhost:5173', artifactHash }
const access = domain => ({ category: 'interface', domain, operation: 'access', scope: {kind: 'exact', value: domain} })
const requireScope = (category, domain, operation, kind, value) => ({category, domain, operation, scope: { kind, value }})
const options = { extensions: ['extension:payment'] }
const permissions = {
  link: access('link'),
  network: requireScope('network', 'link', 'link.open', 'origin', 'https://example.com'),
  resource: requireScope('resource', 'link', 'link.open', 'exact', 'https://example.com/post/123'),
  extension: requireScope('extension:payment', 'link', 'link.open', 'exact', 'invoice:123'),
  fs: access('fs'),
  shared: requireScope('resource', 'fs', 'fs.read', 'directory', '/shared'),
  file: requireScope('resource', 'fs', 'fs.read', 'exact', '/shared/report.md'),
  private: requireScope('resource', 'fs', 'fs.read', 'exact', '/shared-private/report.md'),
}
const request = { principal, sessionId: 'frame:1', requestId: 'request:1', requirements: [permissions.network] }
const allow = (id, permission) => ({ id, principal, permission, effect: 'allow', lifetime: 'persistent' })
const session = (id, permission) => ({ ...allow(id, permission), lifetime: 'session', sessionId: request.sessionId })
const grants = {
  access: allow('interface', permissions.link),
  network: allow('network', permissions.network),
  resource: allow('resource', permissions.resource),
  denial: { ...allow('deny-destination', permissions.network), effect: 'deny' },
  extension: allow('extension', permissions.extension),
  session: session('session', permissions.network),
  once: { ...session('once', permissions.network), lifetime: 'once', requestId: request.requestId },
  fs: allow('fs', permissions.fs),
  directory: allow('shared', permissions.shared),
  high: allow('😀', permissions.network),
  low: allow('\ue000', permissions.network),
}

const scopes = {
  origin: ['HTTPS://EXAMPLE.COM:443', 'https://café.example.com', 'wss://EXAMPLE.org:443', 'ws://example.org:80',
    'http://[2001:DB8::1]:80', 'https://example.org:8443', 'https://example.org/?#', 'https://example.org/foo/..',
    'https://user:secret@example.com', 'https://*.example.com', 'javascript:alert(1)', 'https://example.com/path',
    'https://example.com?query=1', 'https://example.com/#fragment', 'https://:pwd@example.com', 'invalid'],
  directory: ['/', '/shared', '/shared/item', '/shared/../secret', '/shared/%2e%2e/secret', '/shared//file',
    '/shared\\secret', 'relative/path', '/dir/', '/.', '/#', '/?', ''],
  ice: ['STUN:RELAY.EXAMPLE', 'stun:127.1', 'turns:HOST?transport=tcp', 'StUnS:[2001:DB8::1]', 'turns:host:00003?TRANSPORT=TCP',
    'turn:relay.example:3478?transport=udp', 'turn:user:password@host', 'turn:host/path', 'turn:host#fragment', 'turn:host:65536',
    'stun:host?transport=udp', 'https://host', 'turn:host:0', 'turn:host:000001', 'stun:', 'turn:K.ſ', 'turn:host:xx', 'stun',
    'stun:[::1]:3478', 'turn:[::1', 'turn:host', 'stun:[0.0.0.1]'],
  exact: ['opaque:value', '/shared/a', '/../', '', 'bad\u007fkey'],
}

const normalization = []
for (const [kind, samples] of Object.entries(scopes)) {
  for (const value of samples) {
    const input = {kind, value}
    try {
      normalization.push({ input, output: api.normalizePermissionScope(input) })
    } catch {
      normalization.push({ input, output: null })
    }
  }
}

function stateFor(names) {
  return names.reduce((state, name) => api.putPermissionGrant(state, grants[name], options), api.createPermissionState())
}

function trace(names, needs = ['network'], overrides = {}) {
  const state = stateFor(names)
  const input = { ...request, requirements: needs.map(name => permissions[name]), ...overrides }
  const decision = api.evaluatePermissions(state, input, options)
  const consumed = api.consumePermissionGrants(state, input, options)
  return { names, needs, overrides, decision, retained: consumed.state.grants.map(g => g.id) }
}

const cases = [
  trace([]),
  trace(['access']),
  trace(['network']),
  trace(['access', 'network']),
  trace(['access', 'network', 'denial']),
  trace(['access', 'network'], ['network', 'resource']),
  trace(['access', 'network', 'resource'], ['resource', 'network', 'network', 'link']),
  trace(['once']),
  trace(['access', 'once']),
  trace(['access', 'once'], ['network'], { requestId: 'request:2' }),
  trace(['access', 'once', 'denial']),
  trace(['access', 'once', 'session']),
  trace(['access', 'once', 'session', 'network']),
  trace(['access', 'session'], ['network'], { sessionId: 'frame:2' }),
  trace(['access', 'session'], ['network'], { principal: other }),
  trace(['access', 'extension'], ['extension']),
  trace(['fs', 'directory'], ['file', 'shared']),
  trace(['fs', 'directory'], ['private']),
  trace(['access', 'low', 'high']),
  trace(['access', 'network', 'session', 'once']),
  trace([], ['network', 'file', 'resource']),
]

const subjects = [
  principal, other,
  { ...principal, manifestKey: 'nip5d:15129:' + publisher },
  { ...principal, manifestKey: 'nip5d:5129:' + artifactHash },
  { ...principal, manifestKey: 'nip5d:35129:' + publisher + ':a:b' },
  { ...principal, artifactHash: publisher },
].map(input => ({ input, key: api.permissionPrincipalKey(input), subject: api.permissionRuleSubject(input) }))

function ruleTrace() {
  let rules = api.createPermissionRules()
  const traces = []
  const alice = api.permissionRuleSubject(principal)
  const bob = api.permissionRuleSubject(other)
  for (const [target, action] of [
    [{}, 'allow'],
    [{ domain: 'link' }, 'deny'],
    [{ operation: 'link.open' }, 'ask'],
    [{ operation: 'fs.read' }, 'deny'],
    [{ napplet: alice, operation: 'link.open' }, 'allow'],
    [{ napplet: alice, domain: 'link' }, 'ask'],
    [{ napplet: bob }, 'deny'],
    [{ napplet: alice, operation: 'link.open' }, null],
    [{ napplet: alice, domain: 'link' }, null],
    [{ napplet: bob }, null],
    [{ operation: 'link.open' }, null],
    [{ domain: 'link' }, null],
    [{}, null],
  ]) {
    rules = api.setPermissionRule(rules, target, action ?? undefined)
    const serialized = api.serializePermissionRules(rules)
    const actions = [principal, other].flatMap(p =>
      [permissions.link, permissions.resource, permissions.file].map(req =>
        api.resolvePermissionRule(rules, p, req)))
    traces.push({ target, action, actions, serialized })
  }
  return traces
}

function admissionTrace() {
  const members = { a: principal, b: other, c: { ...principal, manifestKey: 'nip5d:15129:' + publisher } }
  let state = api.createPermissionState()
  const traces = []
  const make = id => ({ ...session(id, permissions.link), principal: members[id[0]] })
  const policy = { maxGrants: 6, maxGrantsPerPrincipal: 4 }
  for (const [ids, keep = []] of [
    [['a0', 'a1', 'a2', 'a3']],
    [['b0', 'b1']],
    [['a4'], ['a0']],
    [['a2']],
    [['b2']],
    [['c0', 'c1']],
    [['b3', 'b4'], ['b0', 'b1']],
    [['c2', 'c2']],
  ]) {
    const incoming = ids.map(make)
    const result = api.admitPermissionGrants(state, incoming, policy, keep)
    state = result.state
    traces.push({ incoming, keep, retained: state.grants.map(g => g.id), evicted: result.evicted.map(g => g.id) })
  }
  return { policy, traces }
}

const durable = stateFor(['access', 'network', 'session', 'once', 'extension'])
const serialized = api.serializePermissions(durable)
const revoked = api.revokePermissionGrant(durable, 'network')
const malformed = [null, [], {}, { version: 2, grants: [] }, { version: 1, grants: {} }, { version: 1, grants: [grants.once] },
  { version: 1, grants: [grants.access, grants.access] }, { version: 1, grants: [{ ...grants.access, sessionId: null }] },
  { version: 1, grants: [grants.access, { ...grants.network, principal: other }] },
  { version: 1, grants: [{...grants.access, permission: { ...permissions.network, domain: undefined }}] }]
  .map(item => {
    const raw = JSON.stringify(item)
    return { raw, reason: api.deserializePermissions(raw, options).reason }
  })

const vectors = {
  admission: admissionTrace(), rules: ruleTrace(), malformed, serialized, revoked: api.serializePermissions(revoked),
  roundTrip: api.deserializePermissions(serialized, options).state.grants,
  other,
  options, grants, permissions, request, normalization, cases, subjects,
  bounds: api.permissionLimits(),
  implicit: api.evaluatePermissions(api.createPermissionState(), request, { maxRequirements: 1 }),
}
process.stdout.write(JSON.stringify(vectors, null, 2) + '\n')
