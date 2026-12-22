// Trusted UI server. Only startup configuration from Rust selects the
// executable and optional shell command. No HTTP parameter reaches a shell.
import { createServer } from 'node:http'
import { spawn } from 'node:child_process'
import { watchFile, unwatchFile } from 'node:fs'
import { createInterface } from 'node:readline'
import { once } from 'node:events'
import { randomBytes } from 'node:crypto'

const input = createInterface({ input: process.stdin, crlfDelay: Infinity })
const [first] = await once(input, 'line')
const { executable, options, html, debounceMs } = JSON.parse(first)
const token = randomBytes(24).toString('hex')
const clients = new Map()
let nextClient = 0
const notify = data => process.stdout.write(JSON.stringify(data) + '\n')
const log = line => notify({ event: 'log', line })
function diagnostic(line) {
  log(line)
  console.error(line)
}

// The trusted Rust owner may address an existing stream through the private
// command pipe. HTTP clients cannot choose a stream id or write an event.
input.on('line', line => {
  const { client, chunk, end } = JSON.parse(line)
  const stream = clients.get(client)
  if (!stream) return
  if (end) stream.response.end()
  else if (typeof chunk === 'string') stream.response.write(chunk)
})
let active
let watcher
let timer
let closing = false

function openBrowser(url) {
  const { platform } = process
  const command = platform === 'darwin' ? 'open' : platform === 'win32' ? 'explorer.exe' : 'xdg-open'
  const child = spawn(command, [url], { stdio: 'ignore' })
  child.on('error', error => diagnostic('Open the printed URL in a browser. ' + error.message))
  child.unref()
}

function argumentsFor(query) {
  const profile = query.get('profile') ?? options.profile
  if (!['minimal', 'full'].includes(profile)) return null
  const args = ['conformance', '--profile', profile, '--reporter', 'json']
  if (options.browser) args.push('--browser')
  if (options.readyTimeoutMs) args.push('--ready-timeout', String(options.readyTimeoutMs))
  if (options.settleMs) args.push('--settle', String(options.settleMs))
  const domains = query.getAll('domain')
  if (domains.length > 64 || domains.some(name => !/^[a-z][a-z0-9-]{0,62}$/.test(name))) return null
  for (const name of domains) args.push('--domain', name)
  return args
}

function run(args, response) {
  if (active) return response.writeHead(409).end('Another run is in progress')
  const child = active = spawn(executable, args, { stdio: ['ignore', 'pipe', 'pipe'] })
  const output = []
  const errors = []
  child.stdout.on('data', chunk => output.push(chunk))
  child.stderr.on('data', chunk => errors.push(chunk))
  child.on('error', error => errors.push(Buffer.from(error.message)))
  child.on('close', code => {
    active = undefined
    if (code !== 0 && code !== 1) {
      response.writeHead(502).end(Buffer.concat(errors))
      return
    }
    response.writeHead(200, { 'Content-Type': 'application/json' }).end(Buffer.concat(output))
  })
}

const server = createServer((request, response) => {
  const host = '127.0.0.1:' + server.address().port
  response.setHeader('Cache-Control', 'no-store')
  response.setHeader('X-Content-Type-Options', 'nosniff')
  response.setHeader('Referrer-Policy', 'no-referrer')
  if (request.headers.host !== host || request.url.length > 8192) return response.writeHead(403).end()
  const origin = 'http://' + host
  let url
  try { url = new URL(request.url, origin) } catch { return response.writeHead(400).end() }
  if (url.origin !== origin || (request.headers.origin && request.headers.origin !== origin)) {
    return response.writeHead(403).end()
  }
  if (request.method === 'GET' && url.pathname === '/') {
    response.writeHead(200, {
      'Content-Type': 'text/html; charset=utf-8',
      'Content-Security-Policy': "default-src 'none'; script-src 'nonce-" + token +
        "'; style-src 'nonce-" + token + "'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'"
    }).end(html.replaceAll('__TOKEN__', token).replaceAll('__TARGET__', options.browser ? 'Rust + Chromium' : 'Rust native'))
    return
  }
  if (request.method === 'GET' && ['/changes', '/events'].includes(url.pathname)) {
    response.writeHead(200, { 'Content-Type': 'text/event-stream' })
    response.write(': connected\n\n')
    const client = ++nextClient
    clients.set(client, { response, named: url.pathname === '/events' })
    notify({ event: 'connected', client })
    response.on('close', () => {
      clients.delete(client)
      notify({ event: 'closed', client })
    })
    return
  }
  if (request.method === 'POST' && url.pathname === '/run' && request.headers['x-kehto-token'] === token) {
    const args = argumentsFor(url.searchParams)
    if (!args) return response.writeHead(400).end('Invalid profile or domain')
    run(args, response)
    return
  }
  response.writeHead(404).end()
})

function stop(child) {
  if (!child || !child.pid || child.exitCode !== null) return
  if (child === watcher && process.platform !== 'win32') {
    try { process.kill(-child.pid, 'SIGTERM') } catch { child.kill() }
  } else child.kill()
}

function shutdown() {
  if (closing) return
  closing = true
  clearTimeout(timer)
  unwatchFile(executable)
  for (const { response } of clients.values()) response.end()
  server.close()
  server.closeAllConnections()
  stop(active)
  stop(watcher)
  input.close()
}

try {
  server.listen(options.port ?? 0, '127.0.0.1')
  await once(server, 'listening')
  const query = new URLSearchParams({ profile: options.profile })
  for (const domain of options.domains) query.append('domain', domain)
  const url = 'http://127.0.0.1:' + server.address().port + '/?' + query
  process.stdout.write('ready ' + url + '\n')
  log('Kehto conformance UI listening at ' + url)
  if (options.exec) {
    watcher = spawn(options.exec, {
      shell: true, detached: process.platform !== 'win32',
      stdio: ['ignore', process.stderr, process.stderr]
    })
    log('Started the companion command')
    watcher.on('error', error => diagnostic(error.message))
    watcher.on('exit', code => {
      if (!closing && code) diagnostic('Companion command exited with code ' + code)
    })
  }
  watchFile(executable, { interval: 300 }, (now, before) => {
    if (!now.isFile() || now.mtimeMs === before.mtimeMs) return
    clearTimeout(timer)
    timer = setTimeout(() => {
      notify({ event: 'rerun' })
      for (const { response, named } of clients.values()) {
        response.write(named ? 'event: rerun\ndata: {}\n\n' : 'data: rebuild\n\n')
      }
    }, debounceMs ?? 300)
  })
  input.on('close', shutdown)
  process.on('SIGINT', shutdown)
  process.on('SIGTERM', shutdown)
  if (options.open) openBrowser(url)
} catch (error) {
  process.stdout.write(error.message + '\n')
  process.exitCode = 2
  shutdown()
}
