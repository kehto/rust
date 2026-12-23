import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { expect, test as base } from '@playwright/test';
import { finalizeEvent, generateSecretKey } from 'nostr-tools/pure';
import { measureAt } from './coverage.mjs';

const parentScript = readFileSync(new URL('parent.js', import.meta.url), 'utf8');
const hostOrigin = 'https://kehto.test';
export const probe = readFileSync(new URL('probe.html', import.meta.url), 'utf8');
const publishers = [generateSecretKey(), generateSecretKey()];

// As in kehto/web's conformance target, a JavaScript publisher signs the exact
// UTF-8 bytes that the Rust verifier receives. No test secret enters the frame.
export function signedDocument({
  html = probe, kind = 35129, publisher = 0, dTag = 'browser',
  required = [], optional = ['shell', 'storage', 'theme', 'inc', 'upload'],
} = {}) {
  const hash = createHash('sha256').update(html).digest('hex');
  const tags = [
    ...(kind === 35129 ? [['d', dTag]] : []),
    ['x', hash],
    ...required.map(domain => ['R', domain]),
    ...optional.map(domain => ['O', domain]),
  ];
  const event = finalizeEvent({
    kind, created_at: 1_760_000_000, tags, content: 'Kehto browser probe',
  }, publishers[publisher]);
  return { html, event, hash };
}

function runDriver(binary) {
  const child = spawn(binary, { stdio: ['pipe', 'pipe', 'inherit'] });
  const exited = once(child, 'exit');
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  async function command(payload) {
    child.stdin.write(JSON.stringify(payload) + '\n');
    const line = await lines.next();
    if (line.done) throw new Error('Rust host exited before replying to ' + payload.op);
    const reply = JSON.parse(line.value);
    if (reply.error) throw new Error(reply.error);
    return reply.value;
  }
  async function stop() {
    child.stdin.end();
    expect(await exited).toEqual([0, null]);
  }
  return { command, stop };
}

async function installParent(page, command, unexpected) {
  const projection = await command({ op: 'script' });
  await page.route('**/*', async route => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin !== hostOrigin || request.frame() !== page.mainFrame()) {
      unexpected.push(request.url());
      return route.abort();
    }
    const js = 'text/javascript';
    if (url.pathname === '/') {
      // No header-level frame-src. The projection must install it itself.
      return route.fulfill({
        contentType: 'text/html',
        headers: { 'Referrer-Policy': 'no-referrer' },
        body: '<!doctype html><meta name="referrer" content="no-referrer"><main></main>' +
          '<script type="module" src="/parent.js"></script>',
      });
    }
    if (url.pathname === '/parent.js') return route.fulfill({ contentType: js, body: parentScript });
    if (url.pathname === '/projection.js') return route.fulfill({ contentType: js, body: projection });
    if (url.pathname === '/inc.js') {
      return route.fulfill({ contentType: js, body: await command({ op: 'incScript' }) });
    }
    if (url.pathname === '/approval.js') {
      return route.fulfill({ contentType: js, body: await command({ op: 'approvalScript' }) });
    }
    if (url.pathname === '/driver' && request.method() === 'POST') {
      try {
        const payload = request.postDataJSON();
        // Preparation and approval controls belong to the Node process.
        if (!['hello', 'message', 'close'].includes(payload?.op)) {
          return route.fulfill({ status: 403, json: { error: 'Host control denied' } });
        }
        return route.fulfill({ json: { value: await command(payload) } });
      } catch (error) {
        return route.fulfill({ status: 400, json: { error: error.message } });
      }
    }
    unexpected.push(request.url());
    return route.abort();
  });
  await page.goto(hostOrigin);
  await page.waitForFunction(() => window.harness !== undefined);
}

function controls(page, slot) {
  const selector = 'iframe[data-slot="' + slot + '"]';
  const inspect = () => page.evaluate(id => window.harness.inspect(id), slot);
  return {
    slot,
    element: page.locator(selector),
    inspect,
    async frame() {
      const handle = await page.locator(selector).elementHandle();
      const frame = await handle.contentFrame();
      await frame.waitForFunction(() => window.moduleStart !== undefined);
      return frame;
    },
    async bound() {
      await expect.poll(inspect).toMatchObject({ accepted: true });
    },
    send(message) {
      return page.evaluate(([id, message]) => window.harness.mounts.get(id).frame.send(message), [slot, message]);
    },
    destroy() {
      return page.evaluate(id => window.harness.mounts.get(id).frame.destroy(), slot);
    },
    resume() {
      return page.evaluate(id => window.harness.mounts.get(id).resume(), slot);
    },
  };
}

function api(page, command) {
  let index = 0;
  async function prepare({
    signed = signedDocument(), domains = ['storage'], window = 'probe-' + index++, typedIncLimit,
  } = {}) {
    const { html, event, hash } = signed;
    const doc = await command({ op: 'prepare', window, html, event, domains, typedIncLimit });
    expect(doc.artifactHash).toBe(hash);
    return { ...doc, typedIncLimit };
  }
  async function mount(doc, options = {}) {
    const { slot, srcdoc, typedIncLimit } = doc;
    const { manual, hold, deny, fail, shadow, observer } = options;
    await page.evaluate(input => window.harness.mount(input), {
      slot, srcdoc, typedIncLimit, manual, hold, deny, fail, shadow, observer,
    });
    return controls(page, slot);
  }
  return {
    command, prepare, mount,
    async open(options = {}) {
      return mount(await prepare(options), options);
    },
    // Fault injection for invalid handoffs only. Negative slots cannot bind to Rust.
    fault(srcdoc) {
      return mount({ slot: -(++index), srcdoc });
    },
  };
}

export const test = base.extend({
  projectionCoverage: [measureAt(hostOrigin), { auto: true }],
  exampleBinary: process.env.KEHTO_BROWSER_EXAMPLE,
  host: async ({ page }, use) => {
    const driver = runDriver(process.env.KEHTO_BROWSER_DRIVER);
    const unexpected = [];
    page.on('pageerror', error => unexpected.push(error.message));
    try {
      await installParent(page, driver.command, unexpected);
      await use(api(page, driver.command));
      expect(await page.evaluate(() => window.harness.finish())).toEqual([]);
      expect(unexpected).toEqual([]);
    } finally {
      await driver.stop();
    }
  },
});
export { expect };
