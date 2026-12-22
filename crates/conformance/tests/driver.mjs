// Trusted process fixture. This checks Rust's request protocol and cleanup.
// Chromium exercises the bundled projection in the browser integration job.
import assert from 'node:assert/strict'
import { closeSync } from 'node:fs'
import { createInterface } from 'node:readline'

const output = data => process.stdout.write(JSON.stringify(data) + '\n')
const reader = createInterface({ input: process.stdin })
const lines = reader[Symbol.asyncIterator]()
const next = async () => JSON.parse((await lines.next()).value)
const config = await next()
const mode = process.argv[1]
assert.match(config.srcdoc, /data-kehto-nip5d-injection/)
assert.match(config.tap, /kehtoTraffic/)
assert.match(config.projection, /mountNapplet/)
assert.equal(config.timeout, 1234)
assert.equal(config.settle, 40)
assert.equal(config.port, 1934)

const complete = () => output({ op: 'complete', evidence: {} })

async function exercise() {
  output({ op: 'hello' })
  assert.equal(await next(), true)
  if (config.domains.includes('shell')) {
    output({ op: 'send', message: { type: 'shell.ready' }, receivers: 1 })
    const [environment] = await next()
    assert.equal(environment.type, 'shell.init')
    assert.deepEqual(environment.capabilities.domains, config.domains)
  }
  output({ op: 'send', message: { type: 'theme.get', id: 'driver' }, receivers: 2 })
  const [theme] = await next()
  assert.equal(theme.type, 'theme.get.result')
  assert.equal(theme.id, 'driver')
  complete()
  if (mode === 'failed') process.exitCode = 3
}

switch (mode) {
  case 'error': output({ op: 'error', message: 'driver fault' }); break
  case 'early': complete(); break
  case 'malformed': process.stdout.write('{\n'); break
  case 'binary': process.stdout.write(Buffer.from([0xff, 10])); break
  case 'silent': break
  case 'disconnect': closeSync(0); output({ op: 'hello' }); break
  default: await exercise()
}
reader.close()

