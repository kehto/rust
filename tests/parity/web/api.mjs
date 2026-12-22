// Use the reference project's own TypeScript compiler to follow re-exports,
// type-only symbols and subpath exports without importing any browser workers.
import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join, resolve } from 'node:path'

function entryPoints(web) {
  const sources = []
  const assets = []
  const packages = {}
  for (const dir of readdirSync(join(web, 'packages')).sort()) {
    if (dir === 'paja') continue
    const base = join(web, 'packages', dir)
    const pkg = JSON.parse(readFileSync(join(base, 'package.json'), 'utf8'))
    packages[dir] = pkg.version
    for (const [path, entry] of Object.entries(pkg.exports)) {
      const name = dir + path.slice(1)
      if (entry.types) sources.push([name, resolve(base, entry.types)])
      else assets.push(name)
    }
  }
  return { sources, assets, packages }
}

function params(signature) {
  return signature.parameters.map((param, index) =>
    param.name + (index < signature.minArgumentCount ? '' : '?')
  ).join(', ')
}

function signatures(type) {
  return type.getCallSignatures().map(params).join(' | ')
}

function addMethods(api, name, type, checker, ts) {
  for (const prop of type.getProperties()) {
    const decl = prop.valueDeclaration
    if (!decl || ts.getCombinedModifierFlags(decl) &
      (ts.ModifierFlags.Private | ts.ModifierFlags.Protected)) continue
    const member = checker.getTypeOfSymbolAtLocation(prop, decl).getNonNullableType()
    if (member.getCallSignatures().length > 0) {
      api.methods[name + '.' + prop.name] = signatures(member)
    } else if (decl.type && ts.isTypeLiteralNode(decl.type)) {
      addMethods(api, name + '.' + prop.name, member, checker, ts)
    }
  }
}

function describeModule(path, checker, program, ts) {
  const source = program.getSourceFile(path)
  if (!source) throw new Error('Missing public declarations, build kehto/web first: ' + path)
  const symbol = checker.getSymbolAtLocation(source)
  if (!symbol) throw new Error('Cannot inspect module ' + path)
  const api = { functions: {}, methods: {}, classes: [], types: [], values: [] }
  const names = checker.getExportsOfModule(symbol)
  names.sort((left, right) => left.name < right.name ? -1 : left.name > right.name ? 1 : 0)
  for (const exported of names) {
    const { name } = exported
    const target = exported.flags & ts.SymbolFlags.Alias
      ? checker.getAliasedSymbol(exported) : exported
    if (!target.declarations?.length) throw new Error('Unresolved export ' + name)
    const type = checker.getTypeOfSymbol(target)
    if (type.getCallSignatures().length > 0) {
      api.functions[name] = signatures(type)
    } else if (target.flags & ts.SymbolFlags.Class) {
      api.classes.push(name)
      addMethods(api, name, checker.getDeclaredTypeOfSymbol(target), checker, ts)
    } else if (target.flags & ts.SymbolFlags.Value) {
      api.values.push(name)
    } else {
      api.types.push(name)
      if (target.flags & ts.SymbolFlags.Interface) addMethods(api, name, checker.getDeclaredTypeOfSymbol(target), checker, ts)
    }
  }
  return api
}

export function inventory(web) {
  const { sources, assets, packages } = entryPoints(web)
  const ts = createRequire(join(web, 'package.json'))('typescript')
  const program = ts.createProgram(sources.map(([, path]) => path), {
    module: ts.ModuleKind.NodeNext,
    target: ts.ScriptTarget.ESNext,
    skipLibCheck: true,
    noEmit: true,
    strictNullChecks: true,
  })
  const checker = program.getTypeChecker()
  const entries = {}
  for (const [name, path] of sources) entries[name] = describeModule(path, checker, program, ts)
  return { packages, assets, entries }
}
