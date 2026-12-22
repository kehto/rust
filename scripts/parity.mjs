#!/usr/bin/env node
// Run from the Rust checkout with a separate, already built kehto/web tree.
import { deepStrictEqual, strictEqual } from 'node:assert'
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { inventory } from '../tests/parity/web/api.mjs'
import { capture } from '../tests/parity/web/capture.mjs'

const revision = 'cce65053597a0145130761c2a3689e3a4649d55d'
const root = fileURLToPath(new URL('../', import.meta.url))
const readJson = path => JSON.parse(readFileSync(path, 'utf8'))

export function verifySource(web, expectedRevision = revision) {
  const git = (...args) => execFileSync('git', args, { cwd: web, encoding: 'utf8' }).trim()
  strictEqual(git('rev-parse', 'HEAD'), expectedRevision, 'Check out the pinned web revision')
  // A wildcard path ending at the directory name misses files below it.
  const sources = [
    'package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'tsconfig*.json',
    'packages/*/src/**', 'packages/*/package.json',
    'packages/*/tsconfig*.json', 'packages/*/tsup.config.ts',
  ]
  strictEqual(git('status', '--porcelain', '--', ...sources), '', 'Use a clean web source tree')
}

function snapshot(mode, fixtures, name, data) {
  const path = join(fixtures, name + '.json')
  console.log(mode, name + '.json')
  // Drop undefined fields and normalize JS objects the way JSON transport does.
  const text = JSON.stringify({ revision, ...data }, null, 2) + '\n'
  if (mode === 'record') writeFileSync(path, text)
  else deepStrictEqual(JSON.parse(text), readJson(path))
}

function packageCaptures(web) {
  const scripts = [
    ['acl/tests/capture-web.mjs'],
    ['conformance/scripts/sync-web.mjs'],
    ['firewall/tests/web-vectors.mjs', 'web-vectors.json'],
    ['mocks/scripts/capture.mjs'],
    ['mocks/scripts/cvm.mjs'],
    ['mocks/scripts/devices.mjs'],
    ['mocks/scripts/files.mjs'],
    ['mocks/scripts/intents.mjs'],
    ['mocks/scripts/objects.mjs'],
    ['mocks/scripts/sensors-web.mjs', '../tests/web/sensors.json'],
    ['mocks/scripts/social.mjs'],
    ['mocks/scripts/transfers.mjs'],
    ['nip/tests/auxiliary.mjs', 'auxiliary.json'],
    ['nip/tests/manifests.mjs'],
    ['rate-limit/tests/web.mjs', 'web.json'],
    ['runtime/tests/config-web.mjs', 'fixtures/config.jsonl'],
    ['runtime/tests/denials-web.mjs', 'fixtures/denials.jsonl'],
    ['runtime/tests/inc-web.mjs', 'inc-web.json'],
    ['runtime/tests/permissions-web.mjs', 'permissions-web.json', '--experimental-strip-types'],
    ['services/tests/cvm_protocol/web.mjs'],
    ['services/tests/devices-web.mjs', 'devices-web.json'],
    ['services/tests/files-web.mjs', 'files-web.json'],
    ['services/tests/host/web-fixtures.mjs'],
    ['services/tests/llm/web.mjs'],
    ['services/tests/relay_web.mjs', 'relay_web.json'],
    ['services/tests/social-web.mjs', 'social-web.json'],
    ['shell/src/approval/sync-ui.mjs'],
    ['shell/src/projection/sync-prelude.mjs'],
    ['shell/tests/fixtures/generate.mjs'],
    ['shell/tests/placement-web.mjs', 'placement-vectors.json'],
    ['shell/tests/projection-web.mjs'],
    ['wm/tests/web.mjs', 'web.json', '--experimental-strip-types'],
  ]
  for (const [script, file, ...flags] of scripts) {
    console.log('check', script)
    const path = join(root, 'crates', script)
    const args = file ? [path, web] : [path, web, '--check']
    const emitted = execFileSync(process.execPath, [...flags, ...args], {
      encoding: 'utf8', cwd: root, maxBuffer: 8 * 1024 * 1024,
    })
    if (file) {
      const golden = readFileSync(join(dirname(path), file), 'utf8')
      const parse = file.endsWith('.jsonl')
        ? text => text.trimEnd().split('\n').map(line => JSON.parse(line))
        : JSON.parse
      deepStrictEqual(parse(emitted), parse(golden))
    }
  }
}

export function rustdocTarget(directory = 'target') {
  return resolve(root, directory)
}

export async function runParity({
  mode, checkout, fixtures = join(root, 'tests/parity/fixtures'),
  target = rustdocTarget(process.env.CARGO_TARGET_DIR),
}) {
  if (mode === 'audit') {
    const { audit } = await import('../tests/parity/web/audit.mjs')
    const report = audit(target, readJson(join(fixtures, 'api.json')))
    console.log(report.summary)
    console.log('API report written to', report.path)
    return report.path
  } else if (['check', 'record'].includes(mode) && checkout) {
    const web = resolve(checkout)
    verifySource(web)
    snapshot(mode, fixtures, 'api', inventory(web))
    snapshot(mode, fixtures, 'behavior', await capture(web))
    if (mode === 'check') packageCaptures(web)
  } else {
    throw new Error('Use parity.mjs check|record <built-web-path>, or parity.mjs audit')
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [mode, checkout] = process.argv.slice(2)
  await runParity({ mode, checkout })
}
