// This test needs a built, clean web tree. Run it in the parity job only.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { runParity } from '../../../scripts/parity.mjs'
import { inventory } from './api.mjs'

const checkout = resolve(process.env.KEHTO_WEB)

test('the inventory rejects missing, non-module and unresolved public declarations', t => {
  const scratch = mkdtempSync(join(tmpdir(), 'kehto-declarations-'))
  t.after(() => rmSync(scratch, { recursive: true }))
  const pkg = join(scratch, 'packages', 'broken')
  const types = join(pkg, 'index.d.ts')
  mkdirSync(pkg, { recursive: true })
  mkdirSync(join(scratch, 'node_modules'))
  const compiler = createRequire(join(checkout, 'package.json')).resolve('typescript')
  symlinkSync(compiler, join(scratch, 'node_modules', 'typescript.js'))
  writeFileSync(join(pkg, 'package.json'), JSON.stringify({ exports: { '.': { types: './index.d.ts' } } }))
  assert.throws(() => inventory(scratch), /Missing public declarations/)
  writeFileSync(types, 'declare interface GlobalOnly {}')
  assert.throws(() => inventory(scratch), /Cannot inspect module/)
  writeFileSync(types, "export { Unresolved } from './missing.js'")
  assert.throws(() => inventory(scratch), /Unresolved export Unresolved/)
})

test('recording reproduces both snapshots and a changed delivery fails the comparison', async t => {
  const fixtures = mkdtempSync(join(tmpdir(), 'kehto-capture-'))
  t.after(() => rmSync(fixtures, { recursive: true }))
  await runParity({ mode: 'record', checkout, fixtures })
  for (const name of ['api.json', 'behavior.json']) {
    const expected = new URL('../fixtures/' + name, import.meta.url)
    assert.equal(readFileSync(join(fixtures, name), 'utf8'), readFileSync(expected, 'utf8'))
  }
  const path = join(fixtures, 'behavior.json')
  const edited = JSON.parse(readFileSync(path, 'utf8'))
  const request = edited.host.find(step => step.message?.id === 'early')
  request.sent = []
  writeFileSync(path, JSON.stringify(edited))
  await assert.rejects(runParity({ mode: 'check', checkout, fixtures }), { code: 'ERR_ASSERTION' })
  assert.deepEqual(JSON.parse(readFileSync(path, 'utf8')), edited)
})

test('the command checks all package captures against the pinned web checkout', () => {
  const cli = fileURLToPath(new URL('../../../scripts/parity.mjs', import.meta.url))
  execFileSync(process.execPath, [cli, 'check', checkout], { stdio: 'inherit' })
})

test('the workspace report identifies both host-side and browser-side APIs', async () => {
  const path = await runParity({ mode: 'audit' })
  const report = readFileSync(path, 'utf8')
  for (const pair of [
    /MockDmService\.receive\(.*kehto_mocks::MockService::receive_dm/,
    /MockServiceDefinition\.initialState.*\.state_factory.*pub type MockStateFactory = fn\(/,
    /MockServiceDefinition\.onWindowDestroyed.*\.on_window_destroyed.*Option<fn\(/,
    /ConfigServiceOptions\.onSubscribe.*\.on_subscribe.*FnMut\(/,
    /DmService\.handleMessage.*DmService as kehto_runtime::ServiceHandler>::handle_message/,
    /RelayPlanningServiceHandler\.planRelayOperation\(.*ServiceHandler::plan_relay_operation/,
    /assertNappletFramePolicy\(.*WEB_PROJECTION_JS\.assertNappletFramePolicy/,
    /createBrowserApprovalUi\(.*kehto_shell::.*create_browser_approval_ui/,
    /createNappKeyRegistry.*create_session_registry/,
  ]) assert.ok(pair.test(report), 'Missing API mapping for ' + pair)
  const unreviewed = report.split('\n').filter(line => line.includes('Needs review.'))
  assert.deepEqual(unreviewed, [], 'Review missing web functions in tests/parity/web/differences.mjs')
})
