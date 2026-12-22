// Node serializes page.evaluate callbacks for execution in the browser.
// Attribute the corresponding Chromium ranges to the exact callback source
// in browser.mjs. Node's counters alone cannot prove those bodies executed.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

export const load = createRequire(new URL('../../../tests/browser/package.json', import.meta.url))
const { convert } = await import(pathToFileURL(load.resolve('ast-v8-to-istanbul')))
const { parse } = load('acorn')
const { createFileCoverage } = load('istanbul-lib-coverage')

export const browserFile = 'kehto/browser.mjs'
export const serverFile = 'cli/ui.mjs'
const uiFile = 'cli/ui.html'
const tapFile = 'kehto/tap.js'
export const files = Object.fromEntries([browserFile, serverFile, tapFile, uiFile].map(name =>
  [name, readFileSync(new URL('../src/' + name, import.meta.url), 'utf8')]))
const html = files[uiFile]
const inline = html.match(/<script type="module"[^>]*>([\s\S]*?)<\/script>/)[1]
const totals = Object.fromEntries(Object.keys(files).map(name => [name, {}]))

async function add(name, script, shift = 0, last = Infinity) {
  const code = script.source
  const report = await convert({
    ast: parse(code, { ecmaVersion: 'latest', sourceType: 'module' }),
    code,
    wrapperLength: 0,
    coverage: { ...script, url: 'file:///conformance.js' },
  })
  const coverage = createFileCoverage(Object.values(report)[0])
  for (const [line, count] of Object.entries(coverage.getLineCoverage())) {
    const row = Number(line) + shift
    if (row < 1 || row > last) continue
    assert(Number.isSafeInteger(count) && count >= 0)
    totals[name][row] = (totals[name][row] ?? 0) + count
  }
}

function offset(source, part) {
  const candidates = source.split(part).length - 1
  // A concise callback can be a prefix of another expression. Match the
  // complete argument, including the closing parenthesis in that case.
  const needle = candidates > 1 ? part + ')' : part
  const position = source.indexOf(needle)
  assert(position >= 0 && position === source.lastIndexOf(needle), 'Ambiguous source location')
  return source.slice(0, position).split('\n').length - 1
}

export async function collectUi(scripts) {
  const matches = scripts.filter(({ source }) =>
    source?.replaceAll(/[0-9a-f]{48}/g, '__TOKEN__') === inline)
  assert(matches.length > 0, 'Did not execute the bundled UI script')
  for (const script of matches) await add(uiFile, script, offset(html, inline))
}

async function collectBrowser(scripts) {
  const tap = files[tapFile]
  const driver = files[browserFile]
  for (const script of scripts) {
    const code = script.source
    if (code?.includes(tap)) {
      await add(tapFile, script, -offset(code, tap), tap.trimEnd().split('\n').length)
    } else if (code && driver.includes(code)) {
      await add(browserFile, script, offset(driver, code))
    }
  }
}

export async function report(directory, destination) {
  const nodeModules = new Set()
  for (const name of readdirSync(directory)) {
    const data = JSON.parse(readFileSync(join(directory, name), 'utf8'))
    if (name.startsWith('chromium-')) {
      await collectBrowser(data)
      continue
    }
    for (const script of data.result) {
      for (const file of [browserFile, serverFile]) {
        const source = files[file]
        const size = script.functions[0]?.ranges[0]?.endOffset
        const direct = script.url === new URL('../src/' + file, import.meta.url).href
        const embedded = script.url.endsWith('/[eval1]') && size === source.length
        if (!direct && !embedded) continue
        assert.equal(size, source.length, 'Build the current kehto CLI before running coverage')
        await add(file, { ...script, source })
        nodeModules.add(file)
      }
    }
  }
  assert.equal(nodeModules.size, 2, 'Expected both Node modules')
  const summary = {}
  for (const [name, counts] of Object.entries(totals)) {
    const lines = Object.keys(counts).map(Number)
    const missed = lines.filter(n => !counts[n])
    assert(lines.length > 0, 'No executable lines recorded in ' + name)
    const covered = lines.length - missed.length
    summary[name] = { covered, total: lines.length, missed }
    process.stdout.write(name + ' ' + covered + '/' + lines.length + '\n')
    for (const line of missed) {
      process.stderr.write('  ' + line + '  ' + files[name].split('\n')[line - 1].trim() + '\n')
    }
    if (missed.length) process.exitCode = 1
  }
  writeFileSync(destination, JSON.stringify(summary, null, 2) + '\n')
}

