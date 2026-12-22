// Trusted process fixture. This checks Rust's request protocol and cleanup.
// Chromium exercises the bundled projection in the browser integration job.
import assert from 'node:assert/strict'
import { createInterface } from 'node:readline'

const output = data => process.stdout.write(JSON.stringify(data) + '\n')
const reader = createInterface({ input: process.stdin })
const lines = reader[Symbol.asyncIterator]()
const next = async () => JSON.parse((await lines.next()).value)
const config = await next()
const mode = process.argv[1]
assert.match(config.srcdoc, /data-kehto-nip5d-injection/)
assert.match(config.tap, /kehtoTraffic/)
assert.match(config.projection, /mountNapplet/)
assert.equal(config.timeout, 1234)
assert.equal(config.settle, 40)
assert.equal(config.port, 1934)

const complete = (evidence = {}) => output({ op: 'complete', evidence })

async function trial(name, live, reason) {
  output({ op: 'prepare', trial: name })
  const document = await next()
  assert.match(document.srcdoc, /data-kehto-nip5d-injection/)
  if (live) {
    output({ op: 'hello' })
    assert.equal(await next(), true)
    output({ op: 'send', message: { type: 'theme.get', id: name } })
    const [reply] = await next()
    assert.equal(reply.type, 'theme.get.result')
    assert.equal(reply.id, name)
  }
  output({ op: 'retire', reason, frameRemoved: true })
  const event = await next()
  assert.equal(event.wasBound, live)
  assert.equal(event.stillBound, false)
  assert.equal(event.revocation.reason, reason)
  return { ...event, name, liveBefore: live, attempts: live ? 1 : 0, answered: false }
}

async function exercise() {
  output({ op: 'hello' })
  assert.equal(await next(), true)
  if (mode === 'unknown') return output({ op: 'prepare', trial: 'other' })
  if (mode === 'trials' || mode === 'silent-rogue') {
    const bootstrapFaults = [
      await trial('hello-without-port', false, 'invalid-hello'),
      await trial('hello-with-two-ports', false, 'invalid-hello'),
      await trial('window-message', false, 'window-message')
    ]
    const replacements = [
      await trial('second-hello', true, 'second-hello'),
      await trial('after-window-message', true, 'window-message'),
      await trial('navigation', true, 'second-load')
    ]
    // A completed report with an unexpected delivery must still fail.
    return complete({ bootstrapFaults, replacements, shellProjected: true, windowTrafficIgnored: true, unregistered: {
      completed: true, received: mode === 'trials' ? [{ type: 'shell.init' }] : [], dispatched: [],
      stillLive: true, unrouted: [{ type: 'napplet.hello', origin: 'null', reason: 'unregistered-window' }]
    } })
  }
  if (config.domains.includes('shell')) {
    output({ op: 'send', message: { type: 'shell.ready' }, receivers: 1 })
    const [environment] = await next()
    assert.equal(environment.type, 'shell.init')
    assert.deepEqual(environment.capabilities.domains, config.domains)
  }
  output({ op: 'send', message: { type: 'theme.get', id: 'driver' }, receivers: 2 })
  const [theme] = await next()
  assert.equal(theme.type, 'theme.get.result')
  assert.equal(theme.id, 'driver')
  complete()
  if (mode === 'failed') process.exitCode = 3
}

async function interactive() {
  if (mode === 'bad-record') return process.stdout.write('unreadable\n')
  if (mode === 'bad-start') return output({ op: 'bad-start' })
  if (mode === 'controller-error') return output({ op: 'error', message: 'controller fault' })
  if (config.fault) {
    const reason = mode === 'bad-reason' ? 'unknown' : 'invalid-hello'
    return complete({ reason, frameRemoved: true, attempts: 0, answered: false })
  }
  output({ op: 'hello' })
  assert.equal(await next(), true)
  for (;;) {
    const action = await next()
    if (action.op === 'close') break
    if (mode === 'bad-response') return complete()
    const events = []
    if (action.op === 'deliver') {
      for (const message of action.messages) {
        if (message.type === 'shell.init') events.push(message)
      }
    }
    output({ op: 'observed', evidence: { events, requests: action.requests } })
  }
}

if (config.interactive) await interactive()
else switch (mode) {
  case 'unprepared': output({ op: 'retire', reason: 'host', frameRemoved: true }); break
  case 'unordered': output({ op: 'prepare', trial: 'navigation' }); break
  case 'error': output({ op: 'error', message: 'driver fault' }); break
  case 'early': complete(); break
  case 'malformed': process.stdout.write('{\n'); break
  case 'binary': process.stdout.write(Buffer.from([0xff, 10])); break
  case 'silent': break
  default: await exercise()
}
reader.close()
