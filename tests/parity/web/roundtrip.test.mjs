// This test needs a built, clean web tree. Run it in the parity job only.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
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
  const index = JSON.parse(readFileSync(join(dirname(path), 'parity-index.json'), 'utf8'))
  const inventory = JSON.parse(readFileSync(new URL('../fixtures/api.json', import.meta.url), 'utf8'))
  assert.equal(index.revision, inventory.revision)
  const expected = Object.values(inventory.entries).reduce((count, symbols) =>
    count + Object.values(symbols).reduce((n, group) => n + Object.keys(group).length, 0), 0)
  assert.equal(index.rows.length, expected)
  // Verify deep links as well as page presence. A second trait can give the
  // same method a numbered anchor, even when the public name hasn't changed.
  const pages = new Map()
  for (const row of index.rows) {
    if (row.candidate) {
      const [href, anchor] = row.candidate.href.split('#')
      assert.match(href, /^\/api\/kehto_\w+\//)
      if (!pages.has(href)) {
        pages.set(href, readFileSync(join(dirname(path), 'doc', href.slice('/api/'.length)), 'utf8'))
      }
      if (anchor) assert.ok(pages.get(href).includes('id="' + anchor + '"'), row.candidate.href)
    } else if (['Function', 'Member'].includes(row.kind) && !row.binding) {
      const notes = index.notes.filter(note => note.entry === row.entry && note.names.includes(row.name))
      assert.equal(notes.length, 1, 'Expected one migration note for ' + row.entry + '/' + row.name)
    }
  }
  for (const pair of [
    /MockDmService\.receive\(.*kehto_mocks::MockService::receive_dm/,
    /MockServiceDefinition\.initialState.*\.state_factory.*pub type MockStateFactory = fn\(/,
    /MockServiceDefinition\.onWindowDestroyed.*\.on_window_destroyed.*Option<fn\(/,
    /ConfigServiceOptions\.onSubscribe.*\.on_subscribe.*FnMut\(/,
    /ConfigService\.publishValues.*kehto_services::ConfigHandle::publish_values/,
    /CatalogIntentResolver\.onChanged.*IntentResolver>::on_changed/,
    /IdentityServiceOptions\.getFollows.*\.get_follows.*IdentityQuery<Vec<String>>.*FnMut\(/,
    /CommonServiceOptions\.planRelays.*\.plan_relays.*Box<CommonRelayPlanner>.*Fn/,
    /DmService\.handleMessage.*DmService as kehto_runtime::ServiceHandler>::handle_message/,
    /RelayPlanningServiceHandler\.planRelayOperation\(.*RelayPlanningServiceHandler::plan_relay_operation/,
    /isRelayPlanningServiceHandler\(.*kehto_runtime::is_relay_planning_service_handler/,
    /assertNappletFramePolicy\(.*WEB_PROJECTION_JS\.assertNappletFramePolicy/,
    /createBrowserApprovalUi\(.*kehto_shell::.*create_browser_approval_ui/,
    /createNappKeyRegistry.*create_session_registry/,
    /SeededRng\.next.*next_fraction/,
  ]) assert.ok(pair.test(report), 'Missing API mapping for ' + pair)
  const unreviewed = report.split('\n').filter(line => line.includes('Needs review.'))
  assert.deepEqual(unreviewed, [], 'Review missing web functions in tests/parity/web/differences.mjs')
})
