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
    const probe = window.control = { messages: [], hello: 0, api }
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
        onClose(reason) { probe.closed = reason }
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
    shellProjected,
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

async function helloFault(page) {
  // Separate transport-only negative test. This isolated sender has no
  // signed identity, service grants, host callbacks or Rust registration.
  await page.evaluate(() => {
    const control = window.control
    control.handle.destroy()
    const sample = `<script>
      parent.postMessage({type:"napplet.hello"}, "*")
      const channel = new MessageChannel()
      parent.postMessage({type:"napplet.hello"}, "*", [channel.port2])
    </script>`
    control.invalid = control.api.mountNapplet(document.querySelector('main'), sample, {
      onHello() { control.invalidAccepted = true; return false },
      onMessage() { control.invalidAccepted = true },
      onClose(reason) { control.invalidReason = reason }
    })
  })
  await page.waitForFunction(() => window.control.invalidReason)
  return page.evaluate(() => {
    const { invalid, invalidAccepted, invalidReason } = window.control
    return !invalidAccepted && invalidReason === 'invalid-hello' && !invalid.iframe.isConnected
  })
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
    const { child, status } = await mount(page, settings)
    const evidence = await testShell(page, child, settings)
    return {
      ...evidence, framePolicy: status.locked && status.referrer === 'no-referrer',
      sandbox: evidence.sandbox && status.sandbox === 'allow-scripts',
      helloFault: await helloFault(page)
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
