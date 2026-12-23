#!/usr/bin/env node
import { execFileSync } from 'node:child_process'
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { navigation, packages } from '../docs/.vitepress/navigation.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const built = process.argv.includes('--built')
const metadata = JSON.parse(execFileSync('cargo', [
  'metadata', '--format-version', '1', '--no-deps', '--locked',
], { cwd: root, encoding: 'utf8' }))
const published = metadata.packages.filter(pkg => pkg.publish?.length !== 0)
const errors = []
const fail = problem => errors.push(problem)
const read = path => readFileSync(resolve(root, path), 'utf8')
const rustdoc = name => 'kehto_' + name.replaceAll('-', '_')

function markdown(dir) {
  return readdirSync(resolve(root, dir), { withFileTypes: true }).flatMap(item => {
    if (item.name.startsWith('.') || item.name === 'node_modules') return []
    const path = dir + '/' + item.name
    if (item.isDirectory()) return markdown(path)
    return path.endsWith('.md') ? [path] : []
  })
}

function checkLinks(filename, body) {
  const prose = body.replace(/^```.*?^```$/gms, '').replace(/`[^`\n]*`/g, '')
  for (const [, url] of prose.matchAll(/\]\(([^)\s]+)/g)) {
    if (/^(https?:|mailto:|#)/.test(url)) continue
    const path = decodeURIComponent(url.split(/[?#]/)[0])
    if (path.startsWith('/api/')) {
      if (built) requireFile('site' + path, filename)
      continue
    }
    const full = resolve(root, dirname(filename), path)
    if (!existsSync(full)) fail(filename + ' links to missing ' + url)
  }
}

function requireFile(path, from) {
  const file = resolve(root, path)
  if (!existsSync(file) || !statSync(file).isFile() || !statSync(file).size) {
    fail(from + ' needs ' + relative(root, file))
  }
}

function checkPackage(pkg) {
  const id = pkg.name.slice('kehto-'.length)
  const guide = 'docs/packages/' + id + '.md'
  if (!packages.includes(id)) fail('Add ' + id + ' to navigation')
  requireFile('crates/' + id + '/README.md', pkg.name)
  if (!existsSync(resolve(root, guide))) return fail('Missing ' + guide)
  const page = read(guide)
  if (!page.includes('| Version | `' + pkg.version + '` |')) fail('Check version in ' + guide)
  const destination = '/api/' + rustdoc(id) + '/index.html'
  if (!page.includes('](' + destination + ')')) fail('Add Rust API link to ' + guide)
  if (built) requireFile('site' + destination, pkg.name)
}

function checkPage(path) {
  const html = read(path)
  if (html.includes('href="/api/')) fail(path + ' must include the Pages base path in Rust API links')
  for (const [link] of html.matchAll(/<a\b[^>]*\shref="\/rust\/api\/[^"]+"[^>]*>/g)) {
    if (!link.includes('target="_self"')) fail(path + ' must bypass the client router for Rust API links')
  }
  for (const [, target] of html.matchAll(/(?:href|src)="(\/rust\/[^"#?]*)/g)) {
    const url = decodeURIComponent(target.slice('/rust/'.length))
    const page = url.endsWith('/') || url === '' ? url + 'index.html' : url
    requireFile('site/' + page, path)
  }
}

const guides = markdown('docs')
if (built) requireFile('site/api/web-index.json', 'Web to Rust lookup')
const pages = new Set(navigation.flatMap(group => group.items.map(({ link }) =>
  'docs' + link + (link.endsWith('/') ? 'index' : '') + '.md',
)))
for (const path of pages) requireFile(path, 'Site navigation')
for (const path of guides) {
  if (!pages.has(path)) fail('Missing sidebar entry for ' + path)
  if (built) checkPage(path.replace(/^docs\//, 'site/').replace(/\.md$/, '.html'))
}
const examples = read('tests/docs/src/lib.rs')
const readmes = published.map(pkg => relative(root, pkg.manifest_path).replace('Cargo.toml', 'README.md'))
for (const filename of ['README.md', 'examples/host-shell/README.md', 'examples/flow-web/README.md', ...readmes, ...guides]) {
  if (!existsSync(resolve(root, filename))) continue
  const body = read(filename)
  checkLinks(filename, body)
  if (/^```rust\b/m.test(body) && !examples.includes('"' + '../../../' + filename + '"')) {
    fail('Include ' + filename + ' in tests/docs/src/lib.rs')
  }
}
for (const pkg of published) checkPackage(pkg)
for (const id of packages) {
  if (!published.some(p => p.name === 'kehto-' + id)) fail('Unknown crate ' + id)
}
if (errors.length) {
  for (const message of new Set(errors)) console.error(message)
  process.exitCode = 1
} else {
  console.log('Verified ' + guides.length + ' pages and ' + published.length +
    ' crates' + (built ? ' in the generated site' : ' in the source tree'))
}
