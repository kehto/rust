// Treat public names as discovery aids. The fixture runner checks behavior.
import { readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const code = text => '`' + text.replaceAll('|', '\\|') + '`'

function snake(name) {
  return name.replace(/([a-z0-9])([A-Z])/g, '$1_$2')
    .replace(/([A-Z])([A-Z][a-z])/g, '$1_$2').toLowerCase()
}

function methodKey(name) {
  const members = name.split('.')
  const method = snake(members.pop())
  const owner = members.join('.')
  // Nested object APIs use borrowing views on WmService in Rust.
  const borrow = { 'WmService.window': 'Windows', 'WmService.workspace': 'Workspaces', 'WmService.state': 'State' }
  return (borrow[owner] ?? owner) + '.' + (owner === 'WmService.window' && method === 'move' ? 'move_to' : method)
}

function declaration(html) {
  return html.replace(/<[^>]*>/g, '').replaceAll('&amp;', '&').replaceAll('&lt;', '<')
    .replaceAll('&gt;', '>').replaceAll('&#39;', "'").replace(/\s+/g, ' ').trim()
}

function methods(page, key, kind, output) {
  const service = page.split('id="trait-implementations"')[0]
  for (const [, name, header] of service.matchAll(
    /<section id="(?:ty)?method\.([\w#]+)"[^>]*>.*?<h4 class="code-header">(.*?)<\/h4>/gs,
  )) {
    const signature = declaration(header)
    if (kind === 'trait' || signature.startsWith('pub ')) {
      output.methods.set(key + '.' + name, signature)
    }
  }
}

function inspectRustdoc(target, pkg) {
  const crate = 'kehto_' + pkg.replaceAll('-', '_')
  const base = join(target, 'doc', crate)
  const result = { functions: new Map(), methods: new Map(), types: new Map(), values: new Map() }
  // The CLI is an executable with no corresponding import path.
  if (pkg === 'cli') return result
  const listing = readFileSync(join(base, 'all.html'), 'utf8')
  for (const [, path, kind, name] of listing.matchAll(
    /<a href="((?:\w+\/)*(fn|type|struct|enum|trait|constant|static)\.(\w+)\.html)">/g,
  )) {
    const page = readFileSync(join(base, path), 'utf8')
    const full = path.split('/').slice(0, -1).concat(name).join('::')
    if (kind === 'fn') {
      const match = page.match(/<pre class="rust item-decl"><code>(.*?)<\/code>/s)
      if (!match) throw new Error('Cannot read ' + path + ' from rustdoc')
      result.functions.set(name, declaration(match[1]))
    } else if (kind === 'constant' || kind === 'static') {
      result.values.set(name, full)
    } else {
      result.types.set(name, full)
      if (kind !== 'type') methods(page, name, kind, result)
    }
  }
  if (!result.functions.size && !result.types.size) {
    throw new Error('No public library items read for ' + crate + '. Check the rustdoc output format.')
  }
  return result
}

function compare(entry, web, rust) {
  const rows = []
  for (const [name, params] of Object.entries(web.functions)) {
    rows.push([name + '(' + params + ')', rust.functions.get(snake(name)), 'function'])
  }
  for (const [name, params] of Object.entries(web.methods)) {
    rows.push([name + '(' + params + ')', rust.methods.get(methodKey(name)), 'method'])
  }
  for (const name of web.classes.concat(web.types)) rows.push([name, rust.types.get(name), 'type'])
  for (const name of web.values) rows.push([name, rust.values.get(name), 'value'])
  const functions = rows.filter(row => row[2] === 'function')
  const count = items => items.filter(([, candidate]) => candidate).length + '/' + items.length
  return {
    summary: '| ' + code('@kehto/' + entry) + ' | ' + count(functions) + ' | ' + count(rows) + ' |',
    detail: ['## ' + code('@kehto/' + entry), '',
      '| Kind | Web declaration | Rust candidate |', '| --- | --- | --- |',
      ...rows.map(([webName, rustName, kind]) =>
        '| ' + kind + ' | ' + code(webName) + ' | ' + (rustName ? code(rustName) : 'Unmatched') + ' |'), ''],
  }
}

export function audit(root, api) {
  const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target')
  const crates = new Map()
  const summary = ['| Entry point | Functions | All rows |', '| --- | ---: | ---: |']
  const details = []
  for (const [entry, symbols] of Object.entries(api.entries)) {
    const pkg = entry.split('/')[0]
    if (!crates.has(pkg)) crates.set(pkg, inspectRustdoc(target, pkg))
    const { summary: row, detail } = compare(entry, symbols, crates.get(pkg))
    summary.push(row)
    details.push(...detail)
  }
  const path = join(target, 'parity-report.md')
  writeFileSync(path, [
    '# Public API comparison', '',
    'Source [kehto/web at ' + api.revision.slice(0, 8) + '](https://github.com/kehto/web/tree/' + api.revision + ').', '',
    'Each fraction counts Rust name candidates over web exports at that entry point.',
    'The last column also counts methods and callable interface properties.',
    'A matching name alone says nothing about compatible types or behavior.',
    'Compare the signatures below, then check the recorded scenarios in the parity guide.', '',
    'The inventory repeats re-exports at every public import path.',
    'It matches snake_case functions, methods on the same named type, and exact type and value names.',
    'Nested WM methods use the borrowing view returned by the Rust service.',
    'A missing match may indicate a renamed operation, host responsibility or missing feature.',
    'The CLI ships as a binary. Browser assets and metadata lack typed entry points.', '',
    'Untyped entries include ' + api.assets.map(code).join(', ') + '.', '',
    ...summary, '', ...details,
  ].join('\n'))
  console.log(summary.join('\n'))
  console.log('API report written to', path)
}
