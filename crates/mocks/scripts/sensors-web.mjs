// Run node crates/mocks/scripts/sensors-web.mjs /path/to/kehto-web > crates/mocks/tests/web/sensors.json
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const web = await import(pathToFileURL(join(process.argv[2], 'packages/mocks/dist/index.js')))
const factories = {
  capture: web.createMockCaptureService,
  location: web.createMockLocationService,
  motion: web.createMockMotionService,
}

const traces = []
function scenario(domain, options, run) {
  let now = web.MOCK_EPOCH_SECONDS * 1000
  const queue = []
  const scheduler = {
    schedule(delay, action) {
      const job = { due: now + delay, action }
      queue.push(job)
      return () => { job.cancelled = true }
    },
  }
  function advanceBy(ms) {
    const end = now + ms
    while (queue.sort((a, b) => a.due - b.due)[0]?.due <= end) {
      const job = queue.shift()
      now = job.due
      if (!job.cancelled) job.action()
    }
    now = end
  }

  const service = factories[domain]({ ...options, clock: { now: () => now }, scheduler })
  const steps = []
  const deliveries = []
  function dispatch(windowId, name, fields = {}) {
    const type = domain + '.' + name
    const id = ['subscribe', 'unsubscribe'].includes(name) ? {} : { id: String(steps.length) }
    const message = { type, ...id, ...fields }
    service.handleMessage(windowId, message, value => deliveries.push({ windowId, message: value }))
    steps.push({ windowId, message, deliveries: deliveries.splice(0) })
  }
  function control(method, ...args) {
    const result = method === 'advanceBy' ? advanceBy(...args) : service[method](...args)
    steps.push({ method, args, result, deliveries: deliveries.splice(0) })
  }

  run(dispatch, control)
  service.mock.reset()
  traces.push({ domain, options, steps })
}

scenario('motion', { maxFrequency: 40 }, (send, call) => {
  send('a', 'subscribe', { id: 'invalid' })
  send('a', 'subscribe', { frequency: 'invalid' })
  send('a', 'subscribe', { frequency: 100 })
  call('emitSample')
  send('a', 'permission', { absolute: 1 })
  send('a', 'permission', { absolute: true })
  send('a', 'permission')
  call('emitSample')
  send('b', 'permission')
  send('b', 'subscribe', { frequency: 20 })
  call('setFocus', 'b')
  call('setFocus', 'b')
  call('emitSample')
  call('setFocus', null)
  call('emitSample')
  call('setFocus', 'a')
  send('a', 'unsubscribe', { id: 'invalid' })
  call('emitSample')
  call('revoke', 'a')
  call('emitSample')
  send('a', 'unsubscribe')
  send('b', 'subscribe')
  call('emitSample')
  call('onWindowDestroyed', 'b')
  call('emitSample')
})

scenario('location', { fixLatencyMs: 200 }, (send, call) => {
  send('a', 'current')
  send('a', 'subscribe', { highAccuracy: 'invalid' })
  send('a', 'subscribe', { highAccuracy: true })
  send('a', 'permission', { background: 3 })
  send('a', 'permission', { precise: true, background: true })
  send('a', 'current', { timeout: 199 })
  send('a', 'current', { timeout: 200 })
  call('advanceBy', 100)
  send('a', 'current', { maximumAge: 100, timeout: 0 })
  send('b', 'permission')
  send('b', 'subscribe')
  send('b', 'current', { highAccuracy: true, maximumAge: 100 })
  call('setVisible', 'a', false)
  call('advance')
  call('setVisible', 'b', false)
  send('b', 'current')
  for (let i = 0; i < 7; ++i) call('advance')
  call('setVisible', 'b', true)
  call('onCapabilityRevoked', 'a', null)
  call('revoke', 'b')
  send('b', 'unsubscribe')
  call('advance')
  call('onWindowDestroyed', 'a')
  call('onWindowDestroyed', 'b')
})

for (const domain of ['motion', 'location']) {
  const grant = domain === 'motion' ? 'relative-only' : 'coarse-only'
  const flags = domain === 'motion' ? { absolute: true } : { precise: true, background: true }
  for (const options of [{ unavailable: 'blocked' }, { grant: 'denied' }, { grant }]) {
    scenario(domain, options, (send, call) => {
      send('a', 'subscribe')
      send('a', 'permission', flags)
      call(domain === 'motion' ? 'emitSample' : 'advance')
    })
  }
  scenario(domain, { autoplay: true, tickMs: 50 }, (send, call) => {
    send('a', 'subscribe', domain === 'motion' ? { frequency: 20 } : {})
    send('a', 'permission')
    call('advanceBy', 125)
    call('onWindowDestroyed', 'a')
    call('advanceBy', 100)
  })
}

const request = { source: 'microphone' }
scenario('capture', { info: { retentionMs: 50 } }, (send, call) => {
  send('a', 'info')
  for (const invalid of [null, {}, { source: 'camera' }, { ...request, mimeTypes: true },
    ...[[false], ['bad'], ['audio/webm;a=1;A=2'], ['audio/flac']].map(mimeTypes => ({ ...request, mimeTypes }))]) {
    send('a', 'start', { request: invalid })
  }
  const first = { captureId: 'capture-1' }
  send('a', 'start', { request: { ...request, mimeTypes: ['audio/mp4', 'AUDIO/WEBM; CODECS = "opus"'] } })
  send('a', 'start', { request })
  send('a', 'status', first)
  send('a', 'release', first)
  for (const op of ['status', 'stop', 'cancel', 'release']) send('b', op, first)
  call('expire', first.captureId)
  call('advanceBy', 7)
  send('a', 'stop', first)
  send('a', 'stop', first)
  send('a', 'status', first)
  send('a', 'cancel', first)
  send('a', 'start', { request })
  send('a', 'release', first)
  send('a', 'release', first)
  const second = { captureId: 'capture-2' }
  send('a', 'start', { request })
  send('a', 'cancel', second)
  send('a', 'stop', second)
  call('advanceBy', 50)
  send('a', 'status', second)
  let ordinal = 2
  for (const method of ['userStop', 'userDiscard', 'loseDevice', 'onCapabilityRevoked']) {
    const captureId = 'capture-' + (++ordinal)
    send('a', 'start', { request })
    if (method === 'onCapabilityRevoked') call(method, 'a', null)
    else call(method, captureId)
    send('a', 'status', { captureId })
    call(method === 'loseDevice' ? 'expire' : 'userDiscard', captureId)
    send('a', 'status', { captureId })
  }
  send('a', 'start', { request })
  call('onWindowDestroyed', 'a')
  send('a', 'status', { captureId: 'capture-7' })
})

for (const options of [{ consent: 'deny' }, { permission: 'denied' }]) {
  scenario('capture', options, send => send('a', 'start', { request }))
}

const encode = (_, value) => ArrayBuffer.isView(value) ? Buffer.from(value).toString('base64') : value
process.stdout.write(JSON.stringify(traces, encode, 2) + '\n')
