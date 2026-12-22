// Real CLI through Chromium, plus HTTP and child-lifecycle failures against
// the same bundled loopback server. All test artifacts stay in a temp dir.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { copyFileSync, readFileSync, rmSync, utimesSync, watch, writeFileSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

import { collectUi, files, load, serverFile } from './coverage-report.mjs'

const { chromium } = load('playwright')

function monitor(command, args, env, cwd) {
  const child = spawn(command, args, { env, cwd, stdio: 'pipe', timeout: 90000 })
  const stream = createInterface({ input: child.stdout })
  const first = once(stream, 'line').then(([line]) => line)
  const closed = once(child, 'close').then(([status]) => status)
  let logs = ''
  child.stderr.setEncoding('utf8')
  child.stderr.on('data', data => { logs += data })
  stream.on('close', () => stream.removeAllListeners())
  const startup = Promise.race([first, closed.then(() => {
    throw new Error('Server exited before announcing startup. ' + logs)
  })])
  return { child, startup, closed, logs: () => logs }
}

async function views(page, url) {
  await page.goto(url)
  await page.waitForSelector('#report:visible')
  assert.equal(await page.inputValue('#profile'), 'minimal')
  assert.equal(await page.inputValue('#domains'), 'theme')
  const rows = page.locator('#items details')
  assert.equal(await rows.count(), 214)
  await page.selectOption('#outcome', 'pass')
  await page.selectOption('#variant', 'shell-present')
  await page.fill('#search', 'theme/correlation')
  assert.equal(await rows.count(), 1)
  await rows.first().locator('summary').click()
  assert.match(await rows.first().locator('pre').innerText(), /"status": "pass"/)
  await page.fill('#search', '')
  await page.selectOption('#variant', '')
  await page.selectOption('#outcome', '')
  await page.click('[data-view="coverage"]')
  assert.equal(await rows.count(), 2)
  assert.match(await rows.first().innerText(), /theme\.get/)
  await page.click('[data-view="transcript"]')
  assert(await page.isHidden('#outcome'))
  assert(await rows.count() > 2)
  await page.click('[data-view="checks"]')
  const download = page.waitForEvent('download')
  await page.getByRole('button', { name: 'Download JSON' }).click()
  const file = await download
  assert.equal(file.suggestedFilename(), 'kehto-minimal.json')
  const report = JSON.parse(readFileSync(await file.path(), 'utf8'))
  assert.equal(report.summary.total, 214)
  assert.equal(report.ok, true)
  assert.deepEqual(report.domains, ['theme'])
}

async function rerun(page) {
  await page.fill('#domains', 'bad.domain')
  await page.click('#launch')
  await page.waitForSelector('#status.fail')
  assert.equal(await page.innerText('#status'), 'Invalid profile or domain')
  await page.selectOption('#profile', 'full')
  await page.fill('#domains', 'storage, inc')
  // An update during a run must schedule a second run rather than racing
  // the in-flight request. Observe both requests going through the server.
  const calls = []
  page.on('response', response => {
    if (new URL(response.url()).pathname === '/run') calls.push(response.status())
  })
  const finished = page.waitForResponse(response =>
    new URL(response.url()).pathname === '/run' && calls.length === 2)
  await page.evaluate(() => {
    document.querySelector('form').requestSubmit()
    document.querySelector('form').requestSubmit()
  })
  await finished
  await page.waitForSelector('#report:visible')
  assert.deepEqual(calls, [200, 200])
  assert.deepEqual(new URL(page.url()).searchParams.getAll('domain'), ['storage', 'inc'])
  assert.match(await page.innerText('#status'), /checks passed/)
}

export async function inspectUi(exe, env) {
  const args = ['conformance', '--ui', '--no-open', '--profile', 'minimal', '--domain', 'theme']
  const service = monitor(exe, args, env)
  let browser
  try {
    const line = await service.startup
    assert.match(line, /^Kehto conformance UI: /)
    const url = new URL(line.split(' ').pop())
    browser = await chromium.launch()
    const page = await browser.newPage()
    const errors = []
    page.on('pageerror', error => errors.push(error))
    await page.coverage.startJSCoverage({ resetOnNavigation: false })
    await views(page, url.href)
    await rerun(page)
    await collectUi(await page.coverage.stopJSCoverage())
    assert.deepEqual(errors, [])
  } finally {
    await browser?.close()
    service.child.kill('SIGINT')
    assert.equal(await service.closed, 0, service.logs())
  }
}

function launch(exe, options, env, cwd) {
  const path = fileURLToPath(new URL('../src/' + serverFile, import.meta.url))
  const service = monitor(process.execPath, [path], env, cwd)
  service.child.stdin.write(JSON.stringify({
    executable: exe, html: files['cli/ui.html'], options: { profile: 'minimal', domains: [], ...options },
  }) + '\n')
  return service
}

async function runEndpoint(url, headers) {
  const request = (query, expected) => fetch(new URL('/run' + query, url), { method: 'POST', headers })
    .then(async response => {
      const body = await response.text()
      assert.equal(response.status, expected, body.slice(0, 100))
      return body
    })
  assert.equal((await fetch(new URL('/run', url), { method: 'POST' })).status, 404)
  assert.equal((await fetch(url, { headers: { origin: 'https://other.invalid' } })).status, 403)
  await request('?profile=invalid', 400)
  await request('?domain=bad.domain', 400)
  assert.match(await request('', 502), /ENOENT/)
  return request
}

export async function inspectServer(exe, directory, env) {
  const local = join(directory, 'kehto')
  // No opener on PATH. The server still prints a usable URL on a headless host.
  const quiet = { ...env, PATH: directory }
  const service = launch(local, {
    open: true, exec: 'exit 7', readyTimeoutMs: 2000, settleMs: 50,
  }, quiet)
  const signal = AbortSignal.timeout(20000)
  try {
    const url = new URL((await service.startup).slice('ready '.length))
    const page = await fetch(url)
    assert.match(page.headers.get('content-security-policy'), /frame-ancestors 'none'/)
    const token = (await page.text()).match(/nonce="([0-9a-f]{48})"/)[1]
    const collision = launch(local, { port: Number(url.port) }, env)
    const error = await collision.startup
    collision.child.stdin.end()
    assert.match(error, /EADDRINUSE/)
    assert.equal(await collision.closed, 2)
    const request = await runEndpoint(url, { 'x-kehto-token': token })
    const updates = await fetch(new URL('/changes', url), { signal })
    const events = updates.body.getReader()
    const notice = async () => new TextDecoder().decode((await events.read()).value)
    assert.match(await notice(), /connected/)
    const named = await fetch(new URL('/events', url), { signal })
    const feed = named.body.getReader()
    const next = async () => new TextDecoder().decode((await feed.read()).value)
    assert.match(await next(), /connected/)
    const event = data => service.child.stdin.write(JSON.stringify(data) + '\n')
    event({ client: 9, chunk: 'ignored' })
    event({ client: 2, chunk: 'event: selected\ndata: example\n\n' })
    assert.match(await next(), /event: selected/)
    copyFileSync(exe, local)
    const changed = new Date(Date.now() + 3000)
    utimesSync(local, changed, changed)
    assert.match(await notice(), /rebuild/)
    assert.match(await next(), /event: rerun/)
    event({ client: 2, end: true })
    assert.equal((await feed.read()).done, true)
    const report = JSON.parse(await request('?domain=storage', 200))
    assert.deepEqual(report.domains, ['storage'])
    assert.equal(report.profile, 'minimal')
    await events.cancel()
    assert.match(service.logs(), /Open the printed URL/)
    assert.match(service.logs(), /Companion command exited with code 7/)
  } finally {
    service.child.stdin.end()
    assert.equal(await service.closed, 0, service.logs())
    rmSync(local, { force: true })
  }
}


async function marker(directory, name) {
  const watcher = watch(directory)
  const signal = AbortSignal.timeout(10000)
  try {
    while (!existsSync(join(directory, name))) await once(watcher, 'change', { signal })
  } finally {
    watcher.close()
  }
}

export async function inspectShutdown(directory, env) {
  // The trusted companion and the report process both mark receipt of
  // SIGTERM. Their own time limit also bounds cleanup if the test fails.
  const worker = `
    const { writeFileSync } = require('node:fs')
    const name = require('node:path').basename(process.argv[1])
    process.on('SIGTERM', () => {
      writeFileSync(name + '.stopped', '')
      process.exit(0)
    })
    writeFileSync(name + '.ready', '')
    setTimeout(() => process.exit(3), 25000)
  `
  writeFileSync(join(directory, 'conformance'), worker)
  writeFileSync(join(directory, 'companion.cjs'), worker)
  const service = launch(process.execPath, {
    exec: '"' + process.execPath + '" companion.cjs',
  }, env, directory)
  let interrupted
  try {
    const url = new URL((await service.startup).slice('ready '.length))
    const page = await fetch(url)
    const token = (await page.text()).match(/nonce="([0-9a-f]{48})"/)[1]
    await marker(directory, 'companion.cjs.ready')
    const endpoint = new URL('/run', url)
    const options = { method: 'POST', headers: { 'x-kehto-token': token } }
    interrupted = fetch(endpoint, options).catch(error => error)
    await marker(directory, 'conformance.ready')
    const concurrent = await fetch(endpoint, options)
    assert.equal(concurrent.status, 409)
    assert.match(await concurrent.text(), /in progress/)
  } finally {
    service.child.stdin.end()
    assert.equal(await service.closed, 0, service.logs())
  }
  assert(await interrupted instanceof Error)
  await marker(directory, 'companion.cjs.stopped')
  await marker(directory, 'conformance.stopped')
}
