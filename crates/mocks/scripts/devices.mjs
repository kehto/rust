// node crates/mocks/scripts/devices.mjs /path/to/built/kehto-web [--check]
// Capture every actual delivery, including unsolicited events across windows.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const checkout = resolve(process.argv[2])
const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: checkout, encoding: 'utf8' }).trim()
if (head !== revision) throw new Error('Expected kehto/web at ' + revision)
const web = await import(pathToFileURL(resolve(checkout, 'packages/mocks/dist/index.js')))
const scenarios = []

// Scheduler callback handles have no wire representation. Compare all
// inspectable state, including gamepad signatures as parsed JSON objects.
function snapshot(key, value) {
  if (key === 'timers' && value instanceof Set) return undefined
  if (value instanceof Map && key === 'subscribers')
    return Object.fromEntries([...value].map(([id, signature]) => [id, JSON.parse(signature)]))
  if (value instanceof Set) return [...value]
  if (value instanceof Map) return Object.fromEntries(value)
  if (ArrayBuffer.isView(value)) return Buffer.from(value).toString('base64')
  return value
}

function scenario(domain, options, exercise) {
  let now = web.MOCK_EPOCH_SECONDS * 1000
  const queue = []
  const scheduler = {
    schedule(ms, callback) {
      const job = { due: now + ms, callback }
      queue.push(job)
      return () => { job.cancelled = true }
    }
  }
  const clock = { now: () => now }
  const entry = web.MOCK_NAP_REGISTRY.find(row => row.domain === domain)
  const service = entry.create({ clock, scheduler, ...options })
  const steps = []
  function perform(input, fn) {
    const start = service.mock.sent.length
    const result = fn()
    const sent = structuredClone(service.mock.sent.slice(start))
    steps.push({ ...input, sent, result })
    return sent[0]?.message.session?.id
  }
  const request = (name, fields = {}, win = 'w1') => {
    const message = { type: domain + '.' + name, ...fields }
    if (domain !== 'gamepad') message.id = 'm' + steps.length
    return perform({ win, message }, () => service.handleMessage(win, message, () => {}))
  }
  const control = (method, ...args) => perform({ method, args }, () => service[method](...args))
  const advance = ms => perform({ ms }, () => {
    const end = now + ms
    while (queue.sort((a, b) => a.due - b.due)[0]?.due <= end) {
      const job = queue.shift()
      now = job.due
      if (!job.cancelled) job.callback()
    }
    now = end
  })
  exercise(request, control, advance)
  scenarios.push({ domain, options, steps, state: service.mock.state() })
}

const serial = { options: { baudRate: 115200 } }
scenario('serial', {}, (request, control) => {
  for (const bad of [{}, { ...serial, filters: [{ bluetoothServiceClassId: 3 }] },
    { ...serial, filters: [{ usbVendorId: 9025, usbProductId: 1 }] }]) request('open', { request: bad })
  const sessionId = request('open', { request: { ...serial, label: 'controller', filters: [{ usbVendorId: 4292 }] } })
  for (const data of [[256], [-1], [1.5], 'text', [], [0, 97, 122, 255]]) request('write', { sessionId, data })
  control('receive', sessionId, [79, 75])
  request('close', { sessionId, reason: 'done' })
  request('close', { sessionId })
  request('write', { sessionId, data: [1] })
  const next = request('open', { request: serial })
  control('disconnect', next)
  control('disconnect', next)
  request('open', { request: serial })
  control('onCapabilityRevoked', 'w1', null)
  control('onWindowDestroyed', 'w1')
})
// A lexical map would place serial-10 before serial-2 during revocation.
scenario('serial', {}, (request, control) => {
  for (let i = 0; i < 10; i++) request('open', { request: serial })
  control('onCapabilityRevoked', 'w1', null)
})
scenario('serial', { echo: false }, request => {
  const sessionId = request('open', { request: serial })
  request('write', { sessionId, data: [97] })
  request('close', { sessionId })
})

const ids = web.MOCK_BLE_UUIDS
const battery = { service: 'battery_service', characteristic: 0x2a19 }
const tx = { service: ids.uartService, characteristic: ids.uartTx }
const rx = { service: ids.uartService, characteristic: ids.uartRx }
const cccd = { ...rx, descriptor: 'client_characteristic_configuration' }
scenario('ble', {}, (request, control) => {
  const filters = [{ services: [0x180f], namePrefix: 'Kehto' }]
  for (const bad of [{}, { filters, acceptAllDevices: true }, { filters: [{ namePrefix: 'Other' }] },
    { filters, exclusionFilters: [{ name: 'Kehto Sensor Tag' }] }, { filters: [{ manufacturerData: [{}] }] }])
    request('open', { request: bad })
  const sessionId = request('open', { request: { filters, label: 'sensor' } })
  request('services', { sessionId })
  for (const target of [battery, cccd, rx, { ...battery, service: 'heart_rate' },
    { ...battery, characteristic: 0x2a37 }, { ...battery, descriptor: 0x2901 }])
    request('read', { sessionId, target })
  for (const target of [tx, cccd, rx, rx]) request('subscribe', { sessionId, target })
  request('read', { sessionId, target: cccd })
  request('write', { sessionId, target: tx, data: [256] })
  for (const target of [cccd, battery, tx]) request('write', { sessionId, target, data: [1, 2] })
  for (const response of ['with-response', 'without-response'])
    request('write', { sessionId, target: tx, data: [104, 105], options: { response } })
  control('notify', sessionId, rx, [10])
  control('notify', sessionId, ids.uartRx, [9])
  control('notify', sessionId, 'absent', [9])
  request('unsubscribe', { sessionId, target: rx })
  request('unsubscribe', { sessionId, target: rx })
  control('notify', sessionId, rx, [10])
  request('close', { sessionId, reason: 'done' })
  request('close', { sessionId })
  const next = request('open', { request: { acceptAllDevices: true } })
  control('disconnect', next, 'device left')
  control('disconnect', next)
  control('onWindowDestroyed', 'w1')
})

const pixel = { x: 1, y: 1, bytes: [12, 34, 56] }
scenario('display', { maxBatchPixels: 2, denied: ['b'], unavailable: ['c'],
  displays: ['a', 'b', 'c'].map(id => ({ id, width: 2, height: 2, type: 'lcd' })) }, (request, control) => {
  request('list')
  for (const displayId of ['a', 'b', 'c', 'missing']) request('push', { displayId, pixels: [pixel] })
  for (const pixels of [[], [pixel, pixel, pixel], [pixel, pixel], [{ ...pixel, x: -1 }],
    [{ ...pixel, y: 2 }], [{ ...pixel, bytes: [1, 2] }], [{ ...pixel, bytes: [1, 256, 2] }]])
    request('push', { displayId: 'a', pixels })
  control('pixelAt', 'a', 1, 1)
  control('onWindowDestroyed', 'w1')
})
const pad = { ...web.standardGamepad(0, 'stick'), buttons: [{ value: 0, touched: false, pressed: false }] }
scenario('gamepad', { pads: [pad, null], autoplay: true, tickMs: 16 }, (request, control, advance) => {
  request('subscribe', { id: 'ignored' })
  request('subscribe')
  request('subscribe', {}, 'w2')
  control('press', 'w1', 0, 0)
  control('press', 'w1', 0, 0)
  control('setAxes', 'w1', 0, [0.5, -2, 0, 0])
  control('release', 'w1', 0, 0)
  control('setFocus', 'w2')
  control('press', 'w2', 0, 0, 0.4)
  advance(32)
  control('disconnect', 0)
  control('connect', { ...pad, index: 2 })
  request('unsubscribe')
  control('onWindowDestroyed', 'w2')
  advance(16)
})
// Late subscribers get their own neutral snapshot before any focus transfer.
scenario('gamepad', { pads: [] }, (request, control) => {
  request('subscribe', {}, 'z')
  request('subscribe', {}, 'a')
  request('subscribe', {}, 'z')
  control('setFocus', 'a')
  request('unsubscribe', {}, 'z')
  request('subscribe', {}, 'z')
  control('setFocus', 'z')
})
scenario('gamepad', { unavailable: 'blocked' }, request => request('subscribe'))

const [alice, bob] = web.MOCK_ACCOUNTS.map(user => user.pubkey)
const direct = pubkey => ({ scope: { type: 'direct', pubkey }, channel: 'chat', protocol: 'chat:live' })
const room = { scope: { type: 'room', room: 'lab' } }
scenario('webrtc', { maxPayloadBytes: 10 }, (request, control, advance) => {
  for (const bad of [null, { scope: { type: 'other' } }, { ...room, channel: 4 },
    { ...room, ordered: 0 }, { ...room, maxRetransmits: -1 }, { scope: { ...room.scope, peers: [4] } }])
    request('open', { request: bad })
  const sessionId = request('open', { request: room })
  request('send', { sessionId, payload: 1 })
  advance(5)
  request('send', { sessionId, payload: 'ééééé' })
  request('send', { sessionId })
  request('send', { sessionId, payload: null })
  for (const bytes of ['AAEC/x==', 'AAEC/w==', 'AAECAwQFBgcICQo=', '', 2])
    request('sendBytes', { sessionId, bytes })
  advance(5)
  request('send', { sessionId, payload: 3 }, 'w2')
  request('send', { sessionId, payload: 3 })
  request('close', { sessionId, reason: false })
  request('close', { sessionId })
  advance(5)
  request('close', { sessionId })
})
scenario('webrtc', { autoAnswer: false }, (request, control) => {
  const sessionId = request('open', { request: direct(bob) })
  control('peerAnswer', sessionId)
  control('peerAnswer', sessionId)
  control('peerMessage', sessionId, { from: alice })
  control('peerBytes', sessionId, 'AQ==')
  control('peerLeave', sessionId)
  control('peerLeave', sessionId)
  const second = request('open', { request: room })
  control('onCapabilityRevoked', 'w1', 'webrtc')
  control('peerAnswer', second)
})
scenario('webrtc', {}, (request, control, advance) => {
  const sessionId = request('open', { request: direct(bob) })
  request('open', { request: direct(alice) }, 'w2')
  advance(5)
  request('send', { sessionId, payload: { from: 'spoof' } })
  request('sendBytes', { sessionId, bytes: 'AAEC/w==' })
  request('close', { sessionId, reason: 'done' })
  control('onWindowDestroyed', 'w1')
})
scenario('webrtc', { autoAnswer: false }, (request, control) => {
  request('open', { request: room })
  request('open', { request: { ...room, ordered: false, maxRetransmits: 0 } }, 'w2')
  const b = request('open', { request: room }, 'w2')
  const c = request('open', { request: room }, 'w3')
  request('send', { sessionId: c, payload: 'all' }, 'w3')
  request('close', { sessionId: b }, 'w2')
  request('open', { request: { scope: { ...room.scope, peers: [alice] } } }, 'w4')
  control('onWindowDestroyed', 'w1')
})

const file = new URL('../tests/web/devices.json', import.meta.url)
const data = JSON.stringify(scenarios, snapshot, 2) + '\n'
if (process.argv.includes('--check')) {
  if (readFileSync(file, 'utf8') !== data) throw new Error('Stale device mock fixture')
} else writeFileSync(file, data)
