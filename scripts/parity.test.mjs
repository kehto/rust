import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { differences } from '../tests/parity/web/differences.mjs'
import { memberNotes } from '../tests/parity/web/member-notes.mjs'
import { memoryStore } from '../tests/parity/web/host.mjs'
import { runParity, rustdocTarget, verifySource } from './parity.mjs'

const read = name => JSON.parse(readFileSync(
  new URL('../tests/parity/fixtures/' + name + '.json', import.meta.url), 'utf8',
))

test('the comparison rejects a different release and edits inside nested package sources', t => {
  const cwd = mkdtempSync(join(tmpdir(), 'kehto-reference-'))
  t.after(() => rmSync(cwd, { recursive: true }))
  const git = (...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim()
  git('init', '--quiet')
  const dir = join(cwd, 'packages', 'runtime', 'src', 'service')
  mkdirSync(dir, { recursive: true })
  const file = join(dir, 'index.ts')
  writeFileSync(file, 'export const limit = 1\n')
  git('add', '--', file)
  git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
    '-c', 'core.hooksPath=' + join(cwd, 'empty-hooks'),
    'commit', '--quiet', '--no-gpg-sign', '-m', 'test: initialize a reference checkout')
  const revision = git('rev-parse', 'HEAD')
  assert.throws(() => verifySource(cwd), /pinned web revision/)
  verifySource(cwd, revision)
  writeFileSync(join(cwd, 'README.md'), 'Updated documentation')
  verifySource(cwd, revision)
  writeFileSync(file, 'export const limit = 2\n')
  assert.throws(() => verifySource(cwd, revision), /clean web source tree/)
  git('add', '--', file)
  assert.throws(() => verifySource(cwd, revision), /clean web source tree/)
})

test('the pinned inventory retains optional types, aliases, callable fields and nested methods', () => {
  const { entries, revision } = read('api')
  assert.equal(revision, read('behavior').revision)
  assert.equal(entries.acl.functions.createState, '(policy?: "permissive" | "restrictive"): AclState')
  assert.equal(entries.nip.functions.resolveNapplet, '(options: ResolveNappletOptions): Promise<ResolvedNapplet>')
  assert.equal(entries['nip/5d'].functions.resolveNapplet, entries.nip.functions.resolveNapplet)
  assert.equal(entries.mocks.methods['MockDmService.receive'],
    '(fromName: string, text: string, conversationId?: string): DmMessage | undefined')
  assert.equal(entries.wm.methods['WmService.window.move'], '(id: WindowId, toWorkspace: WorkspaceId): void')
  assert.ok(entries['acl/capabilities'].values.includes('CAP_DM_READ'))
})

test('capture commands require an explicit web checkout and a recognized mode', async () => {
  await assert.rejects(runParity({ mode: 'check' }), /Use parity.mjs/)
  await assert.rejects(runParity({ mode: 'unknown', checkout: '.' }), /Use parity.mjs/)
})

test('the report follows relative or absolute Cargo target directories', () => {
  const root = fileURLToPath(new URL('../', import.meta.url))
  assert.equal(rustdocTarget(), join(root, 'target'))
  assert.equal(rustdocTarget('build/rust'), join(root, 'build', 'rust'))
  assert.equal(rustdocTarget(tmpdir()), tmpdir())
})

test('the trace store measures UTF-8 bytes and clears only the selected namespace', () => {
  const store = memoryStore()
  store.set('first:name', 'Kehto 🦀')
  store.set('first:extra', 'é')
  store.set('second:name', 'Elsewhere')
  assert.equal(store.calculateBytes('first:'), Buffer.byteLength('first:nameKehto 🦀first:extraé'))
  assert.equal(store.calculateBytes('first:', 'name'), Buffer.byteLength('first:extraé'))
  store.clear('first:')
  assert.equal(store.get('first:name'), null)
  assert.equal(store.get('first:extra'), null)
  assert.equal(store.get('second:name'), 'Elsewhere')
})

test('the audit identifies paths and signatures in real Rust documentation', async t => {
  const target = mkdtempSync(join(tmpdir(), 'kehto-api-'))
  t.after(() => rmSync(target, { recursive: true }))
  // Both crates can build directly with rustdoc. Disabling ACL's optional JSON
  // adapter also proves the report distinguishes missing functions.
  for (const name of ['acl', 'wm']) {
    const file = new URL('../crates/' + name + '/src/lib.rs', import.meta.url)
    execFileSync('rustdoc', [
      '--edition', '2024', '--crate-name', 'kehto_' + name,
      '--output', join(target, 'doc'), fileURLToPath(file),
    ])
  }
  const api = read('api')
  const { acl, wm } = api.entries
  writeFileSync(join(target, 'api.json'), JSON.stringify({ ...api, entries: { acl, wm } }))
  await runParity({ mode: 'audit', fixtures: target, target })
  const report = readFileSync(join(target, 'parity-report.md'), 'utf8')
  assert.match(report, /Functions without a direct match[\s\S]*serialize.*Needs review/)
  assert.match(report, /createState\(.*kehto_acl::create_state.*pub fn create_state\(/)
  assert.match(report, /\bserialize\(.*Unmatched/)
  assert.match(report, /WmService\.window\.move\(.*kehto_wm::Windows::move_to.*pub fn move_to\(/)
  assert.match(report, /WmHostHooks\.selectLayout\(.*kehto_wm::WmHostHooks::select_layout/)

  // Fail closed on changes to the rustdoc format instead of reporting
  // that Rust dropped every export or losing a function signature.
  const doc = join(target, 'doc', 'kehto_acl')
  writeFileSync(join(doc, 'fn.create_state.html'), '')
  await assert.rejects(runParity({ mode: 'audit', fixtures: target, target }), /Cannot read fn.create_state/)
  writeFileSync(join(doc, 'all.html'), '')
  await assert.rejects(runParity({ mode: 'audit', fixtures: target, target }), /No public library items/)
})

test('only unresolved functions get a migration note and each appears once', () => {
  const { entries } = read('api')
  const missing = new Map([
    ['cli', ['isDirectCli']],
    ['runtime', ['createNappKeyRegistry']],
    ['mocks', ['createMockConnectGate', 'normalizeConnectOrigin', 'createMockLlmService']],
  ])
  for (const [pkg, names] of missing) {
    for (const name of names) assert.ok(entries[pkg].functions[name])
  }
  const notes = differences(missing)
  assert.equal(notes.length, 4)
  assert.deepEqual(notes.flatMap(row => row.names), [...missing.values()].flat())
  assert.match(notes[1].disposition, /create_session_registry/)
  assert.match(notes[2].disposition, /CONNECT/)
  assert.match(notes[3].disposition, /LLM/)
})

test('every member note targets a real Web declaration and has a single owner', () => {
  const { entries } = read('api')
  const seen = new Set()
  for (const { entry, names, disposition } of memberNotes) {
    assert.ok(names.length && disposition.trim())
    for (const name of names) {
      const key = entry + '/' + name
      assert.ok(Object.hasOwn(entries[entry].methods, name), key)
      assert.ok(!seen.has(key), key)
      seen.add(key)
    }
  }
})
