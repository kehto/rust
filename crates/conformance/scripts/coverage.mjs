// Run from the workspace root after installing the tests/browser dependencies
// and Playwright's Chromium. The driver and UI are the files bundled by Cargo.
import assert from 'node:assert/strict'
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

import { browserFile, files, report } from './coverage-report.mjs'
import { inspectServer, inspectShutdown, inspectUi } from './coverage-ui.mjs'

const root = fileURLToPath(new URL('../../../', import.meta.url))
const read = path => readFileSync(new URL(path, import.meta.url), 'utf8')
const relativeDriver = new URL('../src/' + browserFile, import.meta.url)
const observer = new URL('observe.mjs', import.meta.url).href
const target = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'], {
  cwd: root, encoding: 'utf8',
})).target_directory
execFileSync('cargo', ['build', '--locked', '-p', 'kehto-cli'], { cwd: root, stdio: 'inherit' })
const exe = join(target, 'debug', 'kehto')
const scratch = mkdtempSync(join(tmpdir(), 'kehto-conformance-'))
const counters = join(scratch, 'v8')
mkdirSync(counters)
const env = { ...process.env, NODE_V8_COVERAGE: counters }
const measure = {
  ...env,
  NODE_OPTIONS: '--import=' + observer,
  KEHTO_BROWSER_COUNTERS: counters,
}

function checkCli() {
  const args = ['conformance', '--browser', '--profile', 'minimal', '--reporter', 'json']
  const result = spawnSync(exe, args, {
    cwd: root, env: measure, encoding: 'utf8', timeout: 90000, maxBuffer: 8 * 1024 * 1024,
  })
  assert.equal(result.status, 0, result.stderr)
  const run = JSON.parse(result.stdout)
  const handoff = run.transcript.find(entry => entry.tap === 'frame' && entry.envelope.type === 'shell.ready')
  assert(handoff.receivers > 0)
  assert.equal(run.summary.fail, 0)
  const loaded = run.checks.filter(row => row.id === 'nip5d/sandbox')
  assert.deepEqual(loaded.map(row => row.status), ['pass', 'pass'])
  for (const row of run.checks.filter(row => row.id === 'nip5d/hello-fault')) {
    assert.deepEqual(row.diagnostics.map(fault => fault.name),
      ['hello-without-port', 'hello-with-two-ports', 'window-message'])
    assert(row.diagnostics.every(fault => fault.revocation.frameRemoved && !fault.wasBound))
  }
  for (const row of run.checks.filter(row => row.id === 'nip5d/source-binding')) {
    const { unregistered } = row.diagnostics
    assert(unregistered.completed)
    assert.deepEqual(unregistered.received, [])
    assert.deepEqual(unregistered.dispatched, [])
    assert.equal(unregistered.unrouted[0].reason, 'unregistered-window')
  }
  for (const row of run.checks.filter(row => row.id === 'nip5d/port-binding')) {
    const { browser } = row.diagnostics
    assert.deepEqual(browser.map(trial => trial.name), ['second-hello', 'after-window-message', 'navigation'])
    assert(browser.every(trial => trial.wasBound && trial.revocation.frameRemoved && !trial.stillBound))
  }
  const missing = spawnSync(exe, args, {
    cwd: scratch, env: { ...env, NODE_PATH: '' }, encoding: 'utf8', timeout: 30000,
  })
  assert.equal(missing.status, 2)
  assert.match(missing.stderr, /Install Playwright/)

  // On an error record the Rust host can stop its child immediately. Wait
  // for the standalone driver's own exit too and check the wire diagnostic.
  const unconfigured = spawnSync(process.execPath, [fileURLToPath(relativeDriver)], {
    cwd: scratch, env: { ...env, NODE_PATH: '' }, input: '{}\n', encoding: 'utf8', timeout: 10000,
  })
  assert.equal(unconfigured.status, 2)
  const diagnostic = JSON.parse(unconfigured.stdout)
  assert.equal(diagnostic.op, 'error')
  assert.match(diagnostic.message, /Install Playwright/)
}

function transportOnly(fault) {
  // Unlike the signed CLI run above, this transport fixture has no Rust
  // account, runtime or backend. Inject a deliberately faulty *test parent*
  // to prove the malformed-hello check observes both callbacks.
  const domains = ['storage', 'theme']
  const prelude = read('../../shell/src/projection/vendor/prelude.html')
    .replace('["__KEHTO_DOMAINS__"]', JSON.stringify(domains))
  const srcdoc = read('../fixtures/probe.html').replace('<head>', () => '<head>' + prelude)
  const source = read('../../shell/src/projection/browser.js')
  const clause = 'else retire(port ? "second-hello" : "invalid-hello");'
  const replacement = 'else { onHello(); onMessage({ type: "unexpected" }); retire("invalid-hello"); }'
  assert(source.includes(clause))
  const projection = fault === 'hello' ? source.replace(clause, replacement) : source
  return { srcdoc, projection, domains, tap: files['kehto/tap.js'], timeout: 3000, settle: 20 }
}

async function checkFault(fault) {
  const child = spawn(process.execPath, [fileURLToPath(relativeDriver)], {
    cwd: root, env: measure, stdio: ['pipe', 'pipe', 'inherit'], timeout: 30000,
  })
  const finished = once(child, 'close')
  const send = record => child.stdin.write(JSON.stringify(record) + '\n')
  const responses = createInterface({ input: child.stdout })
  const config = transportOnly(fault)
  send(config)
  let outcome
  try {
    for await (const line of responses) {
      const item = JSON.parse(line)
      if (item.op === 'hello') send(true)
      else if (item.op === 'prepare') send({ srcdoc: config.srcdoc })
      else if (item.op === 'retire') send({ reason: item.reason })
      else if (item.op === 'send') {
        assert.equal(item.message.type, 'theme.get')
        send(fault === 'theme' ? [] : [{
          type: 'theme.get.result', id: item.message.id,
          theme: { colors: { background: '#000000', text: '#ffffff', primary: '#98c2f0' } },
        }])
      } else {
        outcome = item
        break
      }
    }
  } finally {
    child.stdin.end()
  }
  const [code] = await finished
  if (fault === 'theme') {
    assert.equal(code, 2)
    assert.match(outcome.message, /authenticated theme round trip failed/)
  } else {
    assert.equal(code, 0, outcome?.message)
    assert(outcome.evidence.bootstrapFaults.some(trial => trial.attempts > 0 && trial.answered))
  }
}

try {
  checkCli()
  execFileSync('cargo', ['test', '--locked', '-p', 'kehto-conformance', '--test', 'mutations',
    'custom_browser_plan_runs_in_an_isolated_signed_document'], {
    cwd: root, env: { ...measure, KEHTO_TEST_CHROMIUM: '1' }, stdio: 'inherit',
  })
  await checkFault('theme')
  await checkFault('hello')
  await inspectUi(exe, env)
  await inspectServer(exe, scratch, env)
  await inspectShutdown(scratch, env)
  await report(counters, join(target, 'conformance-coverage.json'))
} finally {
  rmSync(scratch, { recursive: true, force: true })
}
