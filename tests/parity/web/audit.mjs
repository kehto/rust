// Treat public names as discovery aids. The fixture runner checks behavior.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import * as projection from '../../../crates/shell/src/projection/browser.js'
import { differences } from './differences.mjs'
import { memberNotes } from './member-notes.mjs'

const code = text => '`' + text.replaceAll('|', '\\|') + '`'

function snake(name) {
  return name.replace(/([a-z0-9])([A-Z])/g, '$1_$2')
    .replace(/([A-Z])([A-Z][a-z])/g, '$1_$2').toLowerCase()
}

function findMethod(name, methods) {
  if (name === 'MockServiceDefinition.initialState') return methods.get('MockServiceDefinition.state_factory')
  const members = name.split('.')
  const prop = members.pop()
  const method = prop === 'constructor' ? 'new' : snake(prop)
  const owner = members.join('.')
  // The WM uses borrowing views. RelayPlanningServiceHandler inherits the
  // basic service methods in both languages.
  const receiver = {
    'WmService.window': 'Windows',
    'WmService.workspace': 'Workspaces',
    'WmService.state': 'State',
    RelayPlanningServiceHandler: 'ServiceHandler',
  }
  const member = owner === 'WmService.window' && method === 'move' ? 'move_to' : method
  const exact = methods.get(owner + '.' + member) ?? methods.get(receiver[owner] + '.' + member)
  if (exact) return exact
  if (owner === 'ConfigService' && methods.has('ConfigService.handle')) {
    return methods.get('ConfigHandle.' + member)
  }

  // Domain-specific controls in the web mocks share one Rust receiver.
  const domain = /^Mock(\w+)Service$/.exec(owner)?.[1]
  if (!domain) return
  const suffix = snake(domain)
  const keys = [method + '_' + suffix, suffix + '_' + method, method]
  for (const key of keys) {
    const candidate = methods.get('MockService.' + key)
    if (candidate) return candidate
  }
}

function declaration(html) {
  return html.replace(/<[^>]*>/g, '').replaceAll('&amp;', '&').replaceAll('&lt;', '<')
    .replaceAll('&gt;', '>').replaceAll('&#39;', "'").replace(/\s+/g, ' ').trim()
}

function methods(section, key, owner, trait, output, page) {
  for (const [, anchor, name, header] of section.matchAll(
    /<section id="((?:ty)?method\.([\w#]+)(?:-\d+)?)"[^>]*>.*?<h4 class="code-header">(.*?)<\/h4>/gs,
  )) {
    const signature = declaration(header)
    if (trait || signature.startsWith('pub ')) {
      output.methods.set(key + '.' + name, {
        path: owner + '::' + name, signature, href: page + '#' + anchor,
      })
    }
  }
}

const callable = /\b(?:fn|Fn|FnMut|FnOnce)\s*\(/

// Rustdoc lists type aliases after many of the structs that refer to them.
// Resolve them after the full crate has been scanned. A same-named data field
// alone is insufficient evidence of a callback.
function callbacks(fields, aliases, output) {
  for (const { owner, key, name, signature, href } of fields) {
    // Only unwrap pointers and Option. Vec<Callback> is a collection and
    // cannot be called as a method. An alias may have generic arguments.
    const typeName = /^\w+: (?:(?:Option|Box|Arc|Rc)<)*(\w+)\b/.exec(signature)?.[1]
    const alias = aliases.get(typeName)
    if (!alias && !callable.test(signature)) continue
    output.methods.set(key + '.' + name, {
      path: owner + '.' + name,
      href,
      signature: alias ? signature + ' (' + alias + ')' : signature,
    })
  }
}

function inspectRustdoc(target, pkg) {
  const crate = 'kehto_' + pkg.replaceAll('-', '_')
  const base = join(target, 'doc', crate)
  const result = { functions: new Map(), methods: new Map(), types: new Map(), values: new Map() }
  const listing = readFileSync(join(base, 'all.html'), 'utf8')
  const fields = []
  const aliases = new Map()
  for (const [, path, kind, name] of listing.matchAll(
    /<a href="((?:\w+\/)*(fn|type|struct|enum|trait|constant|static)\.(\w+)\.html)">/g,
  )) {
    const page = readFileSync(join(base, path), 'utf8')
    const href = '/api/' + crate + '/' + path
    const full = [crate, ...path.split('/').slice(0, -1), name].join('::')
    if (kind === 'fn' || kind === 'type') {
      const match = page.match(/<pre class="rust item-decl"><code>(.*?)<\/code>/s)
      if (!match) throw new Error('Cannot read ' + path + ' from rustdoc')
      const signature = declaration(match[1])
      if (kind === 'fn') result.functions.set(name, { path: full, signature, href })
      else {
        result.types.set(name, { path: full, href })
        if (callable.test(signature)) aliases.set(name, signature)
      }
    } else if (kind === 'constant' || kind === 'static') {
      result.values.set(name, { path: full, href })
    } else {
      result.types.set(name, { path: full, href })
      // Index only explicit trait implementations on the owning struct.
      // Inherent methods take priority when they have the same name.
      if (kind === 'struct') {
        const impls = page.split('<section id="impl-')
        for (const trait of ['kehto_runtime::ServiceHandler', 'kehto_services::social::IntentResolver']) {
          const prefix = trait.split('::').at(-1) + '-for-'
          const impl = impls.find(section => section.startsWith(prefix))
          if (impl) methods(impl, name, '<' + full + ' as ' + trait + '>', true, result, href)
        }
      }
      methods(page.split('id="trait-implementations"')[0], name, full, kind === 'trait', result, href)
      for (const [, field, header] of page.matchAll(
        /<span id="structfield\.(\w+)"[^>]*>.*?<code>(.*?)<\/code><\/span>/gs,
      )) {
        fields.push({
          owner: full, key: name, name: field, signature: declaration(header),
          href: href + '#structfield.' + field,
        })
      }
    }
  }
  if (!result.functions.size && !result.types.size) {
    throw new Error('No public library items read for ' + crate + '. Check the rustdoc output format.')
  }
  callbacks(fields, aliases, result)
  return result
}

function summaryRow(label, rows) {
  function count(kind) {
    const items = rows.filter(row => row.kind === kind)
    if (!items.length) return '—'
    return items.filter(row => row.candidate).length + '/' + items.length
  }
  const browser = rows.filter(row => row.binding && !row.candidate).length
  const counts = [count('Function'), count('Member'), count('Type'), count('Value'), browser]
  return '| ' + label + ' | ' + counts.join(' | ') + ' |'
}

function memberMigrations(rows) {
  const missing = new Set(rows.filter(row => row.kind === 'Member' && !row.candidate)
    .map(row => row.entry + '/' + row.name))
  return memberNotes.map(({ entry, names, disposition }) => ({
    entry, names: names.filter(name => missing.has(entry + '/' + name)), disposition,
  })).filter(group => group.names.length)
}

function migrationRow({ entry, names, disposition }) {
  return '| ' + code('@kehto/' + entry) + ' | ' + names.map(code).join(', ') + ' | ' + disposition + ' |'
}

function compare(entry, web, rust) {
  const rows = []
  function add(kind, name, signature, candidate) {
    const binding = entry === 'shell' && Object.hasOwn(projection, name)
      ? 'WEB_PROJECTION_JS.' + name : undefined
    rows.push({ entry, kind, name, declaration: name + signature, candidate, binding })
  }
  for (const [name, signature] of Object.entries(web.functions)) {
    add('Function', name, signature, rust.functions.get(snake(name)))
  }
  for (const [name, signature] of Object.entries(web.methods)) {
    add('Member', name, signature, findMethod(name, rust.methods))
  }
  for (const name of web.classes.concat(web.types)) add('Type', name, '', rust.types.get(name))
  for (const name of web.values) add('Value', name, '', rust.values.get(name))
  const detail = rows.map(({kind, declaration, candidate, binding}) => {
    const path = candidate?.path ?? binding
    const location = path ? code(path) : 'Unmatched'
    const signature = candidate?.signature ? code(candidate.signature) : '—'
    return '| ' + kind + ' | ' + code(declaration) + ' | ' + location + ' | ' + signature + ' |'
  })
  return {
    rows,
    unmatched: rows.filter(row => row.kind === 'Function' && !row.candidate && !row.binding)
      .map(row => row.name),
    detail: ['## ' + code('@kehto/' + entry), '',
      '| Kind | Web declaration | Rust or browser candidate | Rust signature |', '| --- | --- | --- | --- |',
      ...detail, ''],
  }
}

export function audit(target, api) {
  const crates = new Map()
  const summary = [
    '| Entry point | Functions | Members | Types | Values | Browser only |',
    '| --- | ---: | ---: | ---: | ---: | ---: |',
  ]
  const details = []
  const allRows = []
  const unmatched = new Map()
  for (const [entry, symbols] of Object.entries(api.entries)) {
    const pkg = entry.split('/')[0]
    if (!crates.has(pkg)) crates.set(pkg, inspectRustdoc(target, pkg))
    const result = compare(entry, symbols, crates.get(pkg))
    allRows.push(...result.rows)
    summary.push(summaryRow(code('@kehto/' + entry), result.rows))
    unmatched.set(entry, result.unmatched)
    details.push(...result.detail)
  }
  summary.push(summaryRow('**All entry points**', allRows))
  const functions = differences(unmatched)
  const members = memberMigrations(allRows)
  // The manual uses the same candidates and reviewed exceptions as CI.
  const index = { revision: api.revision, rows: allRows, notes: [...functions, ...members] }
  writeFileSync(join(target, 'parity-index.json'), JSON.stringify(index) + '\n')
  const path = join(target, 'parity-report.md')
  writeFileSync(path, [
    '# Public API comparison', '',
    'Source [kehto/web at ' + api.revision.slice(0, 8) + '](https://github.com/kehto/web/tree/' + api.revision + ').', '',
    'Each fraction counts Rust name candidates over web exports at that entry point.',
    'Members include methods, constructors and callable properties on interfaces and type aliases.',
    'Browser only counts additional bindings in the parent JavaScript module shipped with kehto-shell.',
    'A matching name alone says nothing about compatible types or behavior.',
    'Compare the signatures below, then check the recorded scenarios in the parity guide.', '',
    'The inventory repeats re-exports at every public import path.',
    'It matches snake_case functions, methods on the same named type, and exact type and value names.',
    'Nested WM methods use the borrowing view returned by the Rust service.',
    'Mock controls also match methods on MockService with a domain prefix or suffix.',
    'Members include inherent methods, trait declarations, ServiceHandler and IntentResolver implementations,',
    'ConfigService controls on ConfigHandle, and public callback fields. Field signatures include the',
    'callback type alias when available. Other trait implementations',
    'and callbacks inside nested adapters may appear unmatched.',
    'A missing match may indicate a renamed operation, host responsibility or missing feature.',
    'The CLI ships as a library and the kehto executable. Browser assets and metadata lack typed entry points.', '',
    'Untyped entries include ' + api.assets.map(code).join(', ') + '.', '',
    ...summary, '', '## Functions without a direct match', '',
    '| Entry point | Web functions | Migration path or gap |', '| --- | --- | --- |',
    ...functions.map(migrationRow), '', '## Members without a direct match', '',
    '| Entry point | Web members | Migration path or gap |', '| --- | --- | --- |',
    ...members.map(migrationRow), '', ...details,
  ].join('\n'))
  return { path, summary: summary.join('\n') }
}
