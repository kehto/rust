// Run against a built kehto/web checkout. The Rust suite replays each case,
// including the UI-visible scopes and retained decisions, without Node or network.
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = resolve(process.argv[2])
const source = path => import(pathToFileURL(resolve(root, path)).href)
const { createRuntime } = await source('packages/runtime/dist/index.js')
const { createMockRuntimeAdapter, createNip5dSessionEntry } = await source('packages/runtime/src/test-utils.ts')
const { createRateLimiter, defaultPromptRateLimitConfig } = await source('packages/rate-limit/dist/index.js')

const artifactHash = 'a'.repeat(64)
const development = {kind: 'development', target: 'http://localhost:5173', artifactHash}
const verified = {kind: 'verified', manifestKey: 'nip5d:15129:' + 'b'.repeat(64), artifactHash}
const allow = {effect: 'allow', lifetime: 'session'}
const network = {category:'network', domain:'network', operation:'network.connect',
  scope: {kind:'origin', value:'https://EXAMPLE.test:443'}}
const defaultAvailable = ['theme', 'link', 'shell', 'resource']

function cancelDuringPrompt(policy, signal) {
  const notified = []
  const removed = () => notified.push('removed')
  signal.addEventListener('abort', removed)
  signal.addEventListener('abort', () => notified.push('first'), {once: true})
  signal.addEventListener('abort', () => notified.push('second'))
  signal.removeEventListener('abort', removed)
  policy.rulesChanged()
  policy.rulesChanged()
  return {notified, aborted: signal.aborted}
}

async function capture({name, available = defaultAvailable, required = ['theme'], optional = [],
  launchRequirements = [], principal = development, answers = [allow], durable = false,
  maxGrants, blockPrompt = false, autoTheme = false, changeRules}) {
  const request = {available, required, optional, launchRequirements}
  const prompts = []
  const permissions = {
    now: () => 0,
    createCancellation: () => new AbortController(),
    schedule(callback, ms) {
      const timer = setTimeout(callback, ms)
      return () => clearTimeout(timer)
    },
    maxGrants,
    persistence: durable ? {load() { return null }, persist() {}} : undefined,
    promptRateLimiter: blockPrompt
      ? createRateLimiter({...defaultPromptRateLimitConfig(), capacity: 0}) : undefined,
    defaultDecision: autoTheme
      ? (_, scopes) => scopes.every(s => s.domain === 'theme') ? 'allow' : 'ask' : undefined,
    prompt: answers.length ? async ({missing, allowLifetimes, signal}) => {
      const answer = answers[prompts.length]
      const status = changeRules ? cancelDuringPrompt(policy, signal) : {}
      prompts.push({missing, allowLifetimes, ...status})
      return answer
    } : undefined,
  }
  const { hooks } = createMockRuntimeAdapter({permissions, isDomainAllowed: () => false})
  const runtime = createRuntime(hooks)
  runtime.sessionRegistry.register('window', {
    ...createNip5dSessionEntry('window', 'app', artifactHash),
    permissionPrincipal: principal,
  })
  const policy = runtime.permissions
  const admission = await policy.admit('window', request)
  const current = policy.isAdmissionCurrent('window', admission)
  const grants = policy.grants.map(({permission, effect, lifetime}) => ({permission, effect, lifetime}))
  const first = policy.grants[0]
  if (first) policy.revoke(first.id)
  const afterRevoke = policy.isAdmissionCurrent('window', admission)
  runtime.destroy()
  return { name, principal, request, answers, durable, maxGrants, blockPrompt, autoTheme, changeRules,
    expected: {admission, current, grants, prompts, afterRevoke} }
}

const cases = [
  {name:'no implicit shell', required:[]},
  {name:'mixed optional declarations', required:['link','link'],
    optional:['theme','theme','resource','link','missing'],
    answers:[allow,{effect:'deny', lifetime:'once'},allow]},
  {name:'missing required', required:['link','missing'], optional:['theme']},
  {name:'malformed domain', optional:['Theme']},
  {name:'invalid launch interface', launchRequirements:[{category:'interface', domain:'theme',
    operation:'access', scope:{kind:'exact',value:'theme'}}]},
  {name:'invalid origin', launchRequirements:[{...network,scope:{kind:'origin', value:'https://example.test/one'}}]},
  {name:'verified launch', launchRequirements:[network], principal:verified, durable:true,
    answers:[{effect:'allow',lifetime:'persistent'}]},
  {name:'development with storage', durable:true},
  {name:'standing rule', required:['link','theme'], autoTheme:true},
  {name:'approval unavailable', answers:[]},
  {name:'session denial', optional:['link'], answers:[{effect:'deny',lifetime:'session'}]},
  {name:'optional cancellation', optional:['link'], answers:[allow,{effect:'cancel'}]},
  {name:'once is insufficient', answers:[{effect:'allow',lifetime:'once'}]},
  {name:'prompt throttled', blockPrompt:true},
  {name:'grant capacity', required:['theme','link'], maxGrants:1},
  {name:'startup grant evicted', optional:['link'], answers:[allow,allow], maxGrants:1},
  {name:'rule change during pending approval', changeRules:true},
]
const vectors = []
for (const test of cases) vectors.push(await capture(test))
process.stdout.write(JSON.stringify(vectors, null, 2) + '\n')
