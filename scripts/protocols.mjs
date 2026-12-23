#!/usr/bin/env node
// The checked-in revisions are the authority for repeatable builds.
// Checking for proposed upstream changes is explicit and never edits the pins.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'

const root = new URL('../', import.meta.url)
const read = path => readFileSync(new URL(path, root), 'utf8')
const lock = JSON.parse(read('protocols.lock.json'))
const naps = 'https://github.com/napplet/naps'
const table = 'docs/reference/protocols.md'

function refs() {
  const projection = read('crates/shell/src/projection/mod.rs')
  const entries = projection.match(/pub const SUPPORTED_DOMAINS:[^=]+= &\[([\s\S]*?)\];/)
  assert(entries, 'Missing browser binding list')
  const bindings = new Set([...entries[1].matchAll(/"([a-z0-9-]+)"/g)].map(m => m[1]))
  for (const binding of bindings) assert(Object.hasOwn(lock.domains, binding), 'Untracked ' + binding)
  const rows = []
  for (const [domain, { path, commit, pr }] of Object.entries(lock.domains)) {
    assert.match(commit, /^[0-9a-f]{40}$/)
    assert.equal(path, 'naps/NAP-' + domain.toUpperCase() + '.md')
    if (pr === null) assert.equal(commit, lock.naps)
    else assert(Number.isSafeInteger(pr) && pr > 0)
    const source = pr ? '[PR ' + pr + '](' + naps + '/pull/' + pr + ')' : 'master'
    const doc = '[' + commit.slice(0, 9) + '](' + naps + '/blob/' + commit + '/' + path + ')'
    const availability = bindings.has(domain) ? 'Available to grant' : 'No bundled binding'
    rows.push('| `' + domain + '` | ' + source + ' | ' + doc + ' | ' + availability + ' |')
  }
  return rows.sort().join('\n')
}

function page() {
  return [
    '# Protocol revisions',
    '',
    'The port compares against [kehto/web at ' + lock.web.slice(0, 8) + '](https://github.com/kehto/web/tree/' + lock.web + ').',
    'Use these revisions when reproducing a wire difference. A later proposal can change the expected result.',
    '',
    '- [NIP-5D, draft 2303](https://github.com/dskvr/nips/blob/' + lock.nip5d + '/5D.md) defines the signed artifact, parent policy and private channel.',
    '- [NIP-5A, draft 2287](https://github.com/hzrd149/nips/blob/' + lock.nip5a + '/5A.md) defines the aggregate used when reading older publications.',
    '- [The web projection](' + naps + '/blob/' + lock.naps + '/projections/web.md) maps a granted domain to a property on `window.napplet`.',
    '',
    'FLOW also requires [Web payloads and single-recipient transfers](' + naps + '/blob/' + lock.flowWeb.commit + '/' + lock.flowWeb.path + ') from [draft ' + lock.flowWeb.pr + '](' + naps + '/pull/' + lock.flowWeb.pr + ').',
    '',
    '## Domain contracts',
    '',
    'Each revision links to the contract text. A bundled binding still needs a host grant and a working handler.',
    'The registry also includes domains used for mock and conformance work. Their presence here grants no applet access.',
    '',
    '| Domain | Source | Revision | Web prelude |',
    '| --- | --- | --- | --- |',
    refs(),
    '',
    '## Updating a revision',
    '',
    'Run `node scripts/protocols.mjs --live` to compare each pinned head with GitHub.',
    'Review the affected message directions, errors, lifecycle and grant checks before updating `protocols.lock.json`.',
    'Regenerate this page with `node scripts/protocols.mjs --write`, then replay the [web comparisons](../parity.md).',
    '',
  ].join('\n')
}

function remote(repo, patterns) {
  const output = execFileSync('git', ['ls-remote', repo + '.git', ...patterns], { encoding: 'utf8' })
  return new Map(output.trim().split('\n').map(line => line.split('\t').reverse()))
}

function compareLive() {
  const napHeads = remote(naps, ['refs/heads/master', 'refs/pull/*/head'])
  const nipHeads = remote('https://github.com/nostr-protocol/nips', ['refs/pull/2303/head', 'refs/pull/2287/head'])
  const checks = [
    ['FLOW Web projection', lock.flowWeb.commit, napHeads.get('refs/pull/' + lock.flowWeb.pr + '/head')],
    ['napplet/naps master', lock.naps, napHeads.get('refs/heads/master')],
    ['NIP-5D', lock.nip5d, nipHeads.get('refs/pull/2303/head')],
    ['NIP-5A', lock.nip5a, nipHeads.get('refs/pull/2287/head')],
  ]
  for (const [domain, { commit, pr }] of Object.entries(lock.domains)) {
    if (pr) checks.push([domain, commit, napHeads.get('refs/pull/' + pr + '/head')])
  }
  for (const [name, pinned, current] of checks) {
    if (pinned === current) continue
    console.error(name, pinned, '->', current ?? 'missing')
    process.exitCode = 1
  }
  if (!process.exitCode) console.log('All tracked draft heads and napplet/naps master match.')
}

const mode = process.argv[2] ?? '--check'
assert(['--check', '--write', '--live'].includes(mode), 'Expected --check, --write or --live')
if (mode === '--write') writeFileSync(new URL(table, root), page())
else assert.equal(read(table), page(), 'Regenerate with node scripts/protocols.mjs --write')
if (mode === '--live') compareLive()
