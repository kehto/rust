import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { plannerTrace, realmTrace, registryTrace } from './boundaries.mjs'
import { hostTrace, shortcutTrace, socialTrace } from './host.mjs'
import { aclTrace, replayTrace } from './policy.mjs'
import { relayTrace } from './relay.mjs'

const fixtures = new URL('../../../crates/nip/tests/fixtures/', import.meta.url)

async function resolveArtifacts(nip) {
  const bytes = readFileSync(new URL('named.html', fixtures))
  const artifacts = {}
  for (const name of ['named', 'root', 'snapshot']) {
    const event = JSON.parse(readFileSync(new URL(name + '.json', fixtures), 'utf8'))
    const resolved = await nip.resolveNapplet({ event, fetchBlob: async () => bytes })
    artifacts[name] = { ...resolved, event }
  }
  return artifacts
}

export async function capture(web) {
  const load = name => import(pathToFileURL(resolve(web, 'packages', name, 'dist/index.js')))
  const [acl, mocks, nip, runtime, services, shell] = await Promise.all(
    ['acl', 'mocks', 'nip', 'runtime', 'services', 'shell'].map(load),
  )
  const artifacts = await resolveArtifacts(nip)
  const { event, dTag, artifactHash } = artifacts.named
  const principal = { dTag, hash: artifactHash }
  const verified = Object.fromEntries(Object.entries(artifacts).map(([name, app]) => [
    name, { dTag: app.dTag, hash: app.artifactHash, catalogId: app.manifest.catalogId },
  ]))
  return {
    verified,
    policies: ['permissive', 'restrictive'].map(policy => aclTrace(acl, principal, policy)),
    replay: replayTrace(runtime, event),
    relay: relayTrace(runtime, event),
    registry: registryTrace(runtime, artifacts),
    planners: plannerTrace(runtime, services, mocks),
    realm: realmTrace(shell),
    ...await hostTrace(runtime, services, artifacts),
    shortcuts: await shortcutTrace(runtime, services, artifacts),
    social: await socialTrace(runtime, mocks, artifacts),
  }
}
