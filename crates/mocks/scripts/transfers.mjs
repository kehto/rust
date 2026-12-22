// Capture sends and control results from the built, pinned @kehto/mocks package.
// Run with the path to the checkout and optionally --check.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))

function simulation() {
  let now = web.MOCK_EPOCH_SECONDS * 1000
  const queue = []
  const clock = { now: () => now }
  const scheduler = {
    schedule(ms, callback) {
      const job = { time: now + ms, callback }
      queue.push(job)
      return () => { job.cancelled = true }
    }
  }
  function advanceBy(ms) {
    const end = now + ms
    while (queue.length) {
      queue.sort((a, b) => a.time - b.time)
      if (queue[0].time > end) break
      const job = queue.shift()
      now = job.time
      if (!job.cancelled) job.callback()
    }
    now = end
  }
  // Rust owns its virtual clock. Reset the injected web clock along with it.
  const resetClock = () => { now = web.MOCK_EPOCH_SECONDS * 1000 }
  return { clock, scheduler, advanceBy, resetClock }
}

const cases = []
function scenario(domain, options, run) {
  const { clock, scheduler, advanceBy, resetClock } = simulation()
  const service = web.MOCK_NAP_REGISTRY.find(entry => entry.domain === domain)
    .create({ ...options, clock, scheduler })
  const steps = []
  function perform(command, ...args) {
    const start = service.mock.sent.length
    let returned
    switch (command) {
      case 'send': service.handleMessage(...args, () => {}); break
      case 'advanceBy': advanceBy(...args); break
      case 'reset': service.mock.reset(); resetClock(); break
      case 'snapshot': {
        const state = service.mock.state()
        returned = Object.fromEntries(args.map(key => [key, state[key]]))
        break
      }
      default: returned = service[command](...args)
    }
    const sent = service.mock.sent.slice(start)
    if (command === 'advance' && domain !== 'pow') returned = undefined
    steps.push(JSON.parse(JSON.stringify({ command, args, sent, returned }, (_, value) =>
      value instanceof Map ? Object.fromEntries(value) : value)))
    return sent.at(-1)?.message
  }
  const send = (method, fields = {}, window = 'A') =>
    perform('send', window, { type: domain + '.' + method, id: String(steps.length + 1), ...fields })
  run(send, perform)
  cases.push({ domain, options, steps })
}

const zap = {
  rail: 'zap', amountMsat: 21500, comment: 'Coffee ☕',
  target: { type: 'zap', eventId: '0123', pubkey: 'feff', address: '30000:feff:thanks', relays: ['wss://example.org', 1] }
}
const lnurl = { rail: 'lnurl', amountMsat: 101, target: { type: 'lnurl', lnurl: 'mock:test' } }
scenario('value', { settleMs: 1200, balanceSats: 80 }, (send, control) => {
  send('quote', { request: zap })
  send('quote', { request: lnurl })
  send('send', { request: zap })
  send('status', { transferId: 'value-1' }, 'B')
  send('status', { transferId: 'value-1' })
  control('advanceBy', 100)
  send('send', { request: lnurl }, 'B')
  send('send', { request: lnurl })
  control('advanceBy', 1100)
  control('failTransfer', 'value-2')
  control('failTransfer', 'value-2', 'already failed')
  control('advanceBy', 400)
  send('status', { transferId: 'value-1' })
  send('status', { transferId: 'value-2' }, 'B')
  control('snapshot', 'balanceMsat', 'timers', 'consentQueue')
  send('send', { request: lnurl })
  control('onWindowDestroyed', 'A')
  control('advanceBy', 1500)
  send('status', { transferId: 'value-4' })
  control('snapshot', 'balanceMsat', 'transfers')
})
scenario('value', { autoApprove: false, balanceSats: 1, maxAmountMsat: 30000 }, (send, control) => {
  send('quote')
  send('send', { request: { ...zap, amountMsat: 0.1 } })
  send('quote', { request: { ...zap, rail: 'none' } })
  send('send', { request: { ...lnurl, amountMsat: 0 } })
  send('send', { request: { ...zap, target: { type: 'zap' } } })
  send('quote', { request: { ...lnurl, target: { type: 'lnurl', lnurl: '' } } })
  send('send', { request: lnurl })
  control('approveNext', true)
  control('approveNext', true)
  control('approveNext', false)
  send('send', { request: zap })
  send('send', { request: lnurl })
  send('send', { request: lnurl })
  control('settle', 'value-3')
  control('settle')
  control('snapshot', 'balanceMsat', 'consentQueue', 'transfers')
})
scenario('value', { rails: ['sample'] }, (send, control) => {
  const request = { rail: 'sample', amountMsat: 5, target: { type: 'demo' }, metadata: { unit: 'test' } }
  for (let i = 0; i < 10; i++) send('send', { request })
  control('failTransfer', 'value-1', 'invoice expired')
  control('settle')
})

const template = { kind: 1, content: 'hello', tags: [['nonce', 'old'], ['t', 'test']] }
const job = (jobId, target = 7, options = {}) => ({ jobId, target, template, options })
scenario('pow', { seed: 23, maxWorkers: 2, stepMs: 750 }, (send, control) => {
  send('mine', job('one', 7, { workers: 4, priority: 2 }))
  send('mineAndPublish', job('two', 4), 'B')
  send('mine', job('three', 24, { timeoutMs: 749 }))
  send('mine', job('four', 9))
  send('queue')
  send('hashrate')
  send('hashrate', {}, 'B')
  send('job', { jobId: 'two' }, 'B')
  send('job', { jobId: 'two' })
  send('pause', { jobId: 'two' })
  send('cancel', { jobId: 'two' })
  control('advance', 1)
  send('job', { jobId: 'one' })
  send('pause', { jobId: 'one' })
  send('resume', { jobId: 'one' })
  send('cancel', { jobId: 'four' })
  send('cancel', { jobId: 'four' })
  send('pause')
  send('mine', job('five', 8))
  send('pause', { jobId: 'five' })
  control('advance', 1)
  send('queue')
  send('resume')
  control('advance', 3)
  send('queue')
  control('onCapabilityRevoked', 'A', 'pow')
  send('job', { jobId: 'one' })
  control('advance', 1)
})
scenario('pow', { denyPublish: true, autoplay: true, tickMs: 500, maxTarget: 256, bitsPerStep: 128 }, (send, control) => {
  send('mineAndPublish', job('a', 256))
  send('mine', { ...job('b'), template: { kind: 1, created_at: 5, content: '' } }, 'B')
  control('advanceBy', 1000)
  send('queue', {}, 'B')
  control('advanceBy', 600)
  send('mine', job('bye', 16))
  send('mine', job('survivor', 5), 'B')
  control('onWindowDestroyed', 'A')
  control('advanceBy', 500)
  control('reset')
  send('mineAndPublish', job('a', 256))
  control('advance', 2)
})
scenario('pow', {}, (send, control) => {
  send('mine', {})
  send('mine', { ...job('x'), template: { kind: 1, content: '', tags: true } })
  send('mine', { ...job('x'), template: { kind: 1, content: '', created_at: -1 } })
  send('mine', job('x', 33))
  send('mine', job('x'))
  send('mine', job('x'))
  send('resume', { jobId: 'x' })
  send('mine', job('y'))
  send('pause', { jobId: 'y' })
  send('pause', { jobId: 'x' })
  send('resume')
  control('advance', 8)
})

const lines = cases.map(({ domain, options, steps }) =>
  '  {"domain":' + JSON.stringify(domain) + ',"options":' + JSON.stringify(options) + ',"steps":[\n' +
  steps.map(step => '    ' + JSON.stringify(step)).join(',\n') + '\n  ]}')
const data = '[\n' + lines.join(',\n') + '\n]\n'
const file = new URL('../tests/web/transfers.json', import.meta.url)
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== data) throw new Error('Stale transfer traces')
} else writeFileSync(file, data)
