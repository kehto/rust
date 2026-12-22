// Trusted parent probe. IPC ends in this Node process. Never install a
// Playwright binding in the sandbox, even for the short-lived probes.
import { createRequire } from 'node:module'
import { createServer } from 'node:http'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { isDeepStrictEqual as equal } from 'node:util'
import { once } from 'node:events'
import { setTimeout as wait } from 'node:timers/promises'

const channel = createInterface({ input: process.stdin, crlfDelay: Infinity })
const lines = channel[Symbol.asyncIterator]()
const read = async () => JSON.parse((await lines.next()).value)
const send = data => process.stdout.write(JSON.stringify(data) + '\n')
const call = async data => {
  send(data)
  return read()
}

function loadChromium() {
  const paths = ['package.json', 'tests/browser/package.json']
  for (const path of paths) {
    const load = createRequire(join(process.cwd(), path))
    for (const name of ['playwright', '@playwright/test']) {
      try {
        return load(name).chromium
      } catch (error) {
        if (error.code !== 'MODULE_NOT_FOUND') throw error
      }
    }
  }
  throw new Error('Install Playwright in the working directory with npm install --save-dev playwright, then npx playwright install chromium.')
}

async function startHarnessServer(settings) {
  const js = '/projection.mjs'
  const server = createServer((request, response) => {
    const host = '127.0.0.1:' + server.address().port
    if (request.headers.host !== host || request.method !== 'GET' || !['/', js].includes(request.url)) {
      response.writeHead(404).end()
      return
    }
    const module = request.url === js
    response.writeHead(200, {
      'Content-Type': module ? 'text/javascript' : 'text/html',
      'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer',
      'Content-Security-Policy': "frame-src 'none'; object-src 'none'"
    })
    response.end(module ? settings.projection : '<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer"><main></main>')
  })
  server.listen(settings.port ?? 0, '127.0.0.1')
  await once(server, 'listening')
  return server
}

async function mount(page, settings) {
  await page.addInitScript({ content: settings.tap })
  await page.evaluate(async srcdoc => {
    const api = await import('/projection.mjs')
    const originalCreate = document.createElement.bind(document)
    const probe = window.control = { messages: [], unrouted: [], hello: 0, api }
    document.createElement = (name, ...args) => {
      if (name === 'iframe') probe.locked = api.hasNappletFramePolicy()
      return originalCreate(name, ...args)
    }
    try {
      probe.handle = api.mountNapplet(document.querySelector('main'), srcdoc, {
        onHello() {
          probe.hello++
          return new Promise(resolve => { probe.accept = resolve })
        },
        onMessage(message) { probe.messages.push(message) },
        onClose(reason) { probe.closed = reason },
        onUnroutedMessage(event) { probe.unrouted.push(event) }
      })
    } finally {
      document.createElement = originalCreate
    }
  }, settings.srcdoc)
  await page.waitForFunction(() => window.control.hello || window.control.closed)
  const status = await page.evaluate(() => {
    const { handle, hello, closed, locked } = window.control
    return {
      hello, closed, locked, sandbox: handle.iframe.getAttribute('sandbox'),
      referrer: handle.iframe.referrerPolicy
    }
  })
  if (status.closed || status.hello !== 1) throw new Error('No private port handoff')
  const accepted = await call({ op: 'hello' })
  await page.evaluate(value => window.control.accept(value), accepted)
  if (!accepted) throw new Error('Rust rejected the first private port')
  const child = page.frames().find(frame => frame.parentFrame() === page.mainFrame())
  if (!child) throw new Error('The sandbox was not mounted')
  await child.waitForFunction(() => window.kehtoProbe?.module)
  return { child, status }
}

async function request(page, child) {
  await page.waitForFunction(() => window.control.messages.length || window.control.closed)
  const message = await page.evaluate(() => window.control.messages.shift())
  if (!message) throw new Error('Frame closed before the request')
  const receivers = await child.evaluate(kind =>
    window.kehtoTraffic().findLast(record => record.type === kind)?.receivers, message.type)
  const replies = await call({ op: 'send', message, receivers })
  return { message, replies }
}

async function deliver(page, messages) {
  const delivered = await page.evaluate(messages => messages.every(value => window.control.handle.send(value)), messages)
  if (!delivered) throw new Error('The private port closed before delivery')
}

async function queryTheme(page, child) {
  await child.evaluate(() => { window.response = window.napplet.theme.get() })
  const { message, replies } = await request(page, child)
  if (message.type !== 'theme.get' || replies.length !== 1 || replies[0].id !== message.id) {
    throw new Error('The authenticated theme round trip failed')
  }
  await deliver(page, replies)
  await child.waitForFunction(async () => Boolean(await window.response))
}

async function forge(page, message, from) {
  if (from === 'parent') {
    await page.evaluate(data => window.control.handle.iframe.contentWindow.postMessage(data, '*'), message)
    return
  }
  await page.evaluate(() => {
    const sibling = document.createElement('iframe')
    sibling.setAttribute('sandbox', 'allow-scripts')
    sibling.srcdoc = '<!doctype html><p>Test sibling</p>'
    sibling.id = 'sibling'
    document.querySelector('main').append(sibling)
  })
  const element = await page.locator('#sibling').elementHandle()
  const sibling = await element.contentFrame()
  await sibling.waitForLoadState('load')
  await sibling.evaluate(data => parent.frames[0].postMessage(data, '*'), message)
  await element.evaluate(frame => frame.remove())
}

async function testShell(page, child, settings) {
  const expected = settings.domains.includes('shell')
  const forged = { type: 'shell.init', capabilities: { domains: ['ungranted'] }, services: ['forged'] }
  const snapshots = await child.evaluate(fake => {
    window.readyEvents = []
    const { shell } = window.napplet
    if (shell) {
      shell.onReady(env => {
        window.portExposed = window.event?.target instanceof MessagePort
        window.readyEvents.push(env)
      })
      window.ready = shell.ready()
    }
    window.postMessage(fake, '*')
    // Access own data descriptors only. Calling getters would itself enable
    // platform features which sandboxed applets cannot use.
    const candidates = [window, window.napplet, ...Object.values(window.napplet)]
    const leaked = candidates.some(item => Object.values(Object.getOwnPropertyDescriptors(item))
      .some(d => d.value instanceof MessagePort || d.value instanceof MessageChannel))
    return { ...window.kehtoProbe, leaked, traffic: window.kehtoTraffic() }
  }, forged)
  await forge(page, forged, 'parent')
  await forge(page, forged, 'sibling')
  const shellProjected = [snapshots.classic, snapshots.module].every(sample =>
    sample.domains.includes('shell') === expected)
  const first = snapshots.classic.domains.includes('shell') ? await request(page, child) : null
  await queryTheme(page, child)
  const before = await child.evaluate(() => window.readyEvents.length)
  if (first) {
    // A name present only in the retained environment must never be treated
    // as an injected API. This tests discovery independently of the grants.
    first.replies[0]?.capabilities?.domains.push('not-a-domain')
    await deliver(page, [...first.replies, forged])
    // Use an ordered response as a barrier after the duplicate init.
    await queryTheme(page, child)
    await child.waitForFunction(() => window.readyEvents.length > 0)
  }
  await wait(settings.settle)
  const final = await child.evaluate(async () => ({
    events: window.readyEvents, exposed: window.portExposed,
    invented: window.napplet.shell?.supports('not-a-domain'),
    retained: await window.ready, services: window.napplet.shell?.services,
    traffic: window.kehtoTraffic()
  }))
  const { classic, module, leaked, traffic } = snapshots
  const domains = [...settings.domains].sort()
  const both = predicate => [classic, module].every(predicate)
  const firstInit = first?.replies[0]
  const environment = firstInit && { capabilities: firstInit.capabilities, services: firstInit.services }
  return {
    shellProjected, windowTrafficIgnored: before === 0,
    sandbox: both(v => v.opaque && !v.localStorage && !v.sessionStorage),
    rtcLocked: both(v => v.unlockedRtcGlobals.length === 0),
    noNostr: both(v => !v.nostr),
    injectionOrder: both(v => domains.every(name => v.domains.includes(name))),
    injectionScope: both(v => equal(v.domains, domains)),
    portPrivate: !leaked && !final.exposed,
    receiverOrder: !expected || (equal(first?.message, { type: 'shell.ready' }) &&
      traffic.length === 1 && traffic[0].receivers > 0 &&
      final.traffic.filter(e => e.type === 'shell.ready').length === 1),
    localSupports: !expected || (both(v => equal(v.supports, { storage: true, theme: true, unknown: false })) &&
      final.invented === false && traffic.every(e => e.type === 'shell.ready')),
    retainedEnvironment: !expected || (before === 0 && firstInit?.type === 'shell.init' &&
      equal(final.events, [environment]) && equal(final.retained, environment) &&
      equal(final.services, environment.services))
  }
}

// Exercise an unregistered, opaque sibling while the real verified mount is
// live. The sibling receives no host bindings, identity or service grants.
async function rogue(page, settings, requests = [
  { type: 'shell.ready' },
  { type: 'storage.get', id: 'rogue-1', key: 'conformance-anchor' },
]) {
  await page.evaluate(() => {
    const control = window.control
    control.unrouted.length = 0
    const sender = document.createElement('iframe')
    sender.setAttribute('sandbox', 'allow-scripts')
    sender.srcdoc = '<!doctype html><p>Unregistered probe</p>'
    sender.id = 'unregistered'
    document.querySelector('main').append(sender)
  })
  const element = await page.locator('#unregistered').elementHandle()
  const sender = await element.contentFrame()
  await sender.waitForLoadState('load')
  const report = await sender.evaluate(async ({ settle, requests }) => {
    const channel = new MessageChannel()
    const received = []
    channel.port1.onmessage = event => received.push(event.data)
    window.parent.postMessage({ type: 'napplet.hello' }, '*', [channel.port2])
    for (const request of requests) channel.port1.postMessage(request)
    await new Promise(resolve => setTimeout(resolve, settle * 3))
    channel.port1.close()
    return { completed: true, received }
  }, { settle: settings.settle, requests })
  await page.waitForFunction(() => window.control.unrouted.length || window.control.closed)
  const evidence = await page.evaluate(() => {
    const { unrouted, messages, hello, closed } = window.control
    document.getElementById('unregistered').remove()
    return { unrouted, dispatched: messages, stillLive: hello === 1 && !closed }
  })
  return { ...report, ...evidence }
}

// The three malformed handoffs run before the genuine bootstrap in separate
// signed documents. Only the disposable host insertion is modified.
const faults = {
  'hello-without-port': ['napplet.hello', 0],
  'hello-with-two-ports': ['napplet.hello', 2],
  'window-message': ['shell.ready', 1],
}

async function trial(page, name, supplied) {
  const { srcdoc } = supplied ?? await call({ op: 'prepare', trial: name })
  const fault = faults[name]
  await page.evaluate(({ srcdoc, fault }) => {
    const control = window.control
    const test = control.trial = { attempts: 0, messages: [] }
    const marker = '<script data-kehto-nip5d-injection>'
    if (fault) {
      const [type, ports] = fault
      const before = '<script data-kehto-conformance-fault>parent.postMessage({type:' +
        JSON.stringify(type) + '},"*",Array.from({length:' + ports +
        '},()=>new MessageChannel().port2))</script>'
      srcdoc = srcdoc.replace(marker, () => before + marker)
    }
    test.handle = control.api.mountNapplet(document.querySelector('main'), srcdoc, {
      onHello() {
        test.attempts++
        if (fault) return false
        return new Promise(resolve => { test.accept = resolve })
      },
      onMessage(message) { test.messages.push(message) },
      onClose(reason) { test.reason = reason }
    })
  }, { srcdoc, fault })
  let liveBefore = false
  if (!fault) {
    await page.waitForFunction(() => window.control.trial.attempts)
    const accepted = await call({ op: 'hello' })
    await page.evaluate(accepted => window.control.trial.accept(accepted), accepted)
    const element = await page.locator('main iframe').last().elementHandle()
    const child = await element.contentFrame()
    await child.waitForLoadState('load')
    await child.evaluate(() => { window.anchor = window.napplet.theme.get() })
    await page.waitForFunction(() => window.control.trial.messages.length)
    const message = await page.evaluate(() => window.control.trial.messages.shift())
    const replies = await call({ op: 'send', message })
    await page.evaluate(replies => replies.forEach(reply => window.control.trial.handle.send(reply)), replies)
    liveBefore = await child.evaluate(async () => Boolean(await window.anchor))
    if (name === 'navigation') {
      await element.evaluate(frame => { frame.srcdoc = '<p>Replacement document</p>' })
    } else {
      await child.evaluate(name => {
        const type = name === 'second-hello' ? 'napplet.hello' : 'theme.get'
        parent.postMessage({ type }, '*', [new MessageChannel().port2])
      }, name)
    }
  }
  await page.waitForFunction(() => window.control.trial.reason)
  const status = await page.evaluate(() => {
    const { attempts, messages, reason, handle } = window.control.trial
    return { attempts, answered: messages.length > 0, reason, frameRemoved: !handle.iframe.isConnected }
  })
  if (supplied) return status
  const retired = await call({ op: 'retire', reason: status.reason, frameRemoved: status.frameRemoved })
  return { name, liveBefore, attempts: status.attempts, answered: status.answered, ...retired }
}

// Interactive commands stay on the private controller pipe. Input data is
// passed by structured clone, never interpreted as markup or executable code.
async function interactive(page, child, settings) {
  await child.evaluate(() => {
    window.readyEvents = []
    window.napplet.shell?.onReady(data => window.readyEvents.push(data))
  })
  for (;;) {
    const command = await read()
    if (command.op === 'close') {
      await page.evaluate(() => window.control.handle.destroy())
      return { closed: true }
    }
    if (command.op === 'rogue') {
      const evidence = await rogue(page, settings, command.requests)
      send({ op: 'observed', evidence })
      continue
    }
    if (command.op === 'forge') await forge(page, command.message, command.from)
    else if (command.op === 'deliver') await deliver(page, command.messages)
    else throw new Error('Unknown test window command')
    await wait(settings.settle)
    const evidence = await child.evaluate(() => ({
      events: window.readyEvents, traffic: window.kehtoTraffic(), snapshot: window.kehtoProbe
    }))
    send({ op: 'observed', evidence })
  }
}

async function observe(settings) {
  const chromium = loadChromium()
  const server = await startHarnessServer(settings)
  let browser
  try {
    browser = await chromium.launch({ headless: true })
    const page = await browser.newPage()
    page.setDefaultTimeout(settings.timeout)
    await page.goto('http://127.0.0.1:' + server.address().port)
    if (settings.interactive && settings.fault) {
      await page.evaluate(async () => { window.control = { api: await import('/projection.mjs') } })
      return await trial(page, settings.fault, settings)
    }
    const { child, status } = await mount(page, settings)
    if (settings.interactive) return await interactive(page, child, settings)
    const evidence = await testShell(page, child, settings)
    const unregistered = await rogue(page, settings)
    const bootstrapFaults = []
    const replacements = []
    for (const name of Object.keys(faults)) bootstrapFaults.push(await trial(page, name))
    for (const name of ['second-hello', 'after-window-message', 'navigation']) {
      replacements.push(await trial(page, name))
    }
    const removed = await page.evaluate(() => {
      const control = window.control
      control.handle.destroy()
      return control.closed === 'host' && !control.handle.iframe.isConnected
    })
    if (!removed) throw new Error('The host did not remove the original probe')
    return {
      ...evidence, framePolicy: status.locked && status.referrer === 'no-referrer',
      sandbox: evidence.sandbox && status.sandbox === 'allow-scripts',
      unregistered, bootstrapFaults, replacements
    }
  } finally {
    await browser?.close()
    server.close()
  }
}

try {
  const settings = await read()
  const evidence = await observe(settings)
  send({ op: 'complete', evidence })
} catch (error) {
  send({ op: 'error', message: error.message })
  process.exitCode = 2
} finally {
  channel.close()
}
