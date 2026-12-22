import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { verifySource } from './parity.mjs'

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
  const read = name => JSON.parse(readFileSync(
    new URL('../tests/parity/fixtures/' + name + '.json', import.meta.url), 'utf8',
  ))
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
