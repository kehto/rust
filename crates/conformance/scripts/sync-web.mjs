// Run with Node >= 22.15 and a built, pinned kehto/web checkout.
// Source values come from the web engine's public exports and its domain fixtures.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { registerHooks } from 'node:module'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const pin = 'cce65053597a0145130761c2a3689e3a4649d55d'
const checkout = resolve(process.argv[2] ?? '.')
assert.equal(execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim(), pin)
const source = pathToFileURL(resolve(checkout, 'packages/conformance') + '/')
const write = (path, data) => {
  const file = new URL('../' + path, import.meta.url)
  const expected = data + '\n'
  if (process.argv.includes('--check')) {
    assert.equal(readFileSync(file, 'utf8'), expected, 'Fixture differs from web: ' + path)
  } else {
    writeFileSync(file, expected)
  }
}
const web = await import(new URL('dist/index.js', source))
const cli = await import(new URL('dist/cli.js', source))
const { MUTATIONS } = await import(new URL('dist/mutations.js', source))
write('fixtures/mutations.json', JSON.stringify(MUTATIONS, null, 2))

// Node's type stripper leaves TypeScript's ESM ".js" source imports intact.
registerHooks({
  resolve(name, context, next) {
    if (name.startsWith('.') && name.endsWith('.js') && context.parentURL?.startsWith(source.href)) {
      const typed = name.slice(0, -3) + '.ts'
      if (existsSync(new URL(typed, context.parentURL))) name = typed
    }
    return next(name, context)
  },
})
const { FIXTURES } = await import(new URL('src/fixtures/index.ts', source))
const { OUTBOX_SEED_EVENT } = await import(new URL("src/fixtures/outbox.ts", source))
write("fixtures/outbox-event.json", JSON.stringify(OUTBOX_SEED_EVENT, null, 2))
const { outboundOperations, inventoryDrift } = await import(new URL('src/catalog/inventory.ts', source))
const { fieldDriftReport } = await import(new URL('src/catalog/field-drift.ts', source))
const { SUPPORTED_DOMAINS } = await import(new URL('src/catalog/domains.ts', source))

// The pinned web implementation also targets an untracked extension, NAP-LLM.
// Its wire surface isn't in the contract set used for this Rust port.
const domains = SUPPORTED_DOMAINS.filter(name => name !== 'llm')
const authority = { ...web.AUTHORITY }
delete authority['nap-llm']
// PR 9 advanced after web's catalog freeze. Wire types and fields are unchanged.
authority['nap-keys'] = { ...authority['nap-keys'], ref: 'f3292a15479a5a99520e89176abba51d6d9a9cef' }
write('fixtures/authority.json', JSON.stringify(authority, null, 2))

const definitions = []
for (const scenario of web.SCENARIOS) {
  for (const { evaluate, ...definition } of scenario.checks) {
    if (definition.domain === 'llm') continue
    definitions.push(JSON.stringify({ scenario: scenario.id, ...definition }))
  }
}
write('fixtures/checks.jsonl', definitions.join('\n'))

// Pin dynamic request timestamps to the web probe publisher's fixture clock.
Date.now = () => 1_760_000_000_000
const inventory = []
const probes = []
const pushes = []
for (const domain of domains) {
  const { findings, contradictions } = fieldDriftReport([domain])
  inventory.push(JSON.stringify({
    domain, operations: outboundOperations(domain), drift: inventoryDrift(domain),
    findings, contradictions: contradictions.map(({ quote, ...row }) => row),
  }))
  const fixture = FIXTURES[domain]
  if (!fixture) {
    assert.equal(domain, 'shell')
    continue
  }
  const cases = [
    ...fixture.cases,
    ...(fixture.pushes ?? []).flatMap(p => [p.subscribe, ...(p.then ?? []), p.unsubscribe]).filter(Boolean),
  ]
  for (const push of fixture.pushes ?? []) {
    const { id, type, subscribe, trigger, match, unsubscribe, broadcast, then, semantics } = push
    pushes.push(JSON.stringify({
      id, type, subscribe: subscribe?.id, trigger, match, unsubscribe: unsubscribe?.id,
      broadcast, then: then?.map(item => item.id), rule: semantics?.rule,
    }))
  }
  for (const { type, id, noId, payload, reply, allowError, fill, semantics } of cases) {
    const envelope = { type, ...(!noId && { id }), ...payload }
    const result = reply === undefined ? type + '.result' : reply
    probes.push(JSON.stringify({ id, envelope, reply: result, allowError, fill, rule: semantics?.rule }))
  }
  for (const { type } of outboundOperations(domain)) {
    assert(cases.some(item => item.type === type), 'Missing fixture ' + type)
  }
}
write('fixtures/inventory.jsonl', inventory.join('\n'))
write('fixtures/requests.jsonl', probes.join('\n'))
write('fixtures/pushes.jsonl', pushes.join('\n'))

// Execute the same mixed pass, fail, warning, skip and specification-gap
// scenario as the web reporter tests. Keep generated data independent of time.
const target = {
  name: 'fake', packages: {}, requiredDomainPolicy: 'warn',
  async boot(variant) {
    return {
      variant, advertised: () => ({ domains: ['theme'], services: [] }),
      transcript: () => [], dispose: async () => {},
    }
  },
}
const outcomes = [
  ['pass', 'nip5d-core', 'nip5d', web.pass('fine')],
  ['fail', 'nap-spec', 'nap-theme', web.fail('broken <here> & "there"', { got: 1 })],
  ['warn', 'kehto-policy', 'nip5d', web.fail('soft')],
  ['skip', 'wire-contract', 'nap-package', web.skip('n/a')],
  ['gap', 'nap-spec', 'nap-theme', web.specGap('NAP-THEME does not decide Z; policy W')],
]
const cases = {
  id: 'mixed', collect: async () => null,
  checks: outcomes.map(([id, scope, source, outcome]) => ({
    id: 'x/' + id, title: id[0], scope, authority: [source],
    severity: id === 'warn' ? 'warning' : 'error', evaluate: () => outcome,
  })),
}
const run = await web.runConformance(target, { profile: 'minimal' }, [cases])
run.authority = Object.fromEntries(['nap-package', 'nap-theme', 'nip5d'].map(key => [key, web.AUTHORITY[key]]))
run.startedAt = new Date(Date.now()).toISOString()
for (const name of ['pretty', 'json', 'junit']) {
  write('tests/web/report.' + name, web.formatReport(run, name).trimEnd())
}

const inputs = [
  [], ['--help'], ['-h'], ['--unknown'], ['--profile', 'other'], ['--domain'],
  ['--reporter', 'yaml'], ['--settle', '0'], ['--ready-timeout', '-2'], ['--port', '65536'],
  ['--out', '--reporter'], ['--ui', '--out', 'x'], ['--exec', 'echo'], ['--no-open'],
  ['--ui', '--exec', 'echo', '--port', '3000', '--no-open'],
  ['--profile', 'minimal', '--domain', 'identity', '--domain', 'theme',
   '--reporter', 'junit', '--out', 'x.xml', '--ready-timeout', '700', '--settle', '50'],
]
const args = inputs.map(args => {
  try { return { args, parsed: cli.parseConformanceArgs(args) } }
  catch (error) { return { args, error: error.message } }
})
write('tests/web/args.json', JSON.stringify(args, null, 2))

// Use web's actual publication and verification path, with its documented
// public test identities. Fixed auxiliary randomness stabilizes the fixture.
const { createRequire } = await import('node:module')
const webRequire = createRequire(new URL('package.json', source))
const cryptoRequire = createRequire(webRequire.resolve('nostr-tools/pure'))
const { schnorr } = cryptoRequire('@noble/curves/secp256k1.js')
const { verifyEvent } = webRequire('nostr-tools/pure')
const { publishAndVerifyProbe } = await import(new URL('src/kehto/manifest.ts', source))
const artifact = readFileSync(new URL('../fixtures/probe.html', import.meta.url), 'utf8')
const manifests = {}
for (const [label, extra] of Object.entries({
  named: {}, secondary: { publisher: 'secondary' }, root: { manifestKind: 15129 },
  snapshot: { manifestKind: 5129 }, required: { requires: ['theme'], optional: [] },
})) {
  const spec = { plan: { label }, dTag: 'kehto-conformance', optional: ['theme'], ...extra }
  const { event } = await publishAndVerifyProbe(spec, artifact)
  const key = Buffer.alloc(32, label === 'secondary' ? 0x22 : 0x11)
  key[31] = label === 'secondary' ? 0x52 : 0x51
  const sig = schnorr.sign(Buffer.from(event.id, 'hex'), key, Buffer.alloc(32))
  manifests[label] = JSON.parse(JSON.stringify({ ...event, sig: Buffer.from(sig).toString('hex') }))
  assert(verifyEvent(manifests[label]))
}
write('fixtures/manifests.json', JSON.stringify(manifests, null, 2))
