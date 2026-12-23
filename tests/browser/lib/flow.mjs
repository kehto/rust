import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, signedDocument, test as base, hostOrigin as origin } from './host.mjs';

const name = 'kehto_flow_web';
const launcher = readFileSync(new URL('../../../examples/flow-web/host.js', import.meta.url));
const document = `<!doctype html><meta name="referrer" content="no-referrer"><main></main>`;
const guest = `<!doctype html><meta charset="utf-8"><script>
  window.received = { opens: [], pulls: [], signals: [], cancellations: [], closed: [], ports: [] };
  const exposed = () => received.ports.push(window.event?.currentTarget instanceof MessagePort);
  window.listen = () => napplet.flow.onOpened(handle => {
    exposed();
    received.opens.push(handle.flowId);
    window.handle = handle;
    handle.onPull(input => { exposed(); received.pulls.push(input); });
    handle.onSignal(signal => { exposed(); received.signals.push(signal); });
    handle.onCancel(item => { exposed(); received.cancellations.push(item); });
    handle.onClosed(reason => { exposed(); received.closed.push(reason); });
  });
  listen();
</script>`;

async function install(page) {
  const directory = process.env.KEHTO_BROWSER_FLOW;
  const assets = new Map([
    ['/', ['text/html', document]],
    ['/host.js', ['text/javascript', launcher]],
    ['/' + name + '.js', ['text/javascript', readFileSync(join(directory, name + '.js'))]],
    ['/' + name + '_bg.wasm', ['application/wasm', readFileSync(join(directory, name + '_bg.wasm'))]],
  ]);
  const unexpected = [];
  let offline = false;
  // WebKit reports blob imports to its inspector too. Route network URLs only.
  await page.route(/^https?:\/\//, route => {
    const url = new URL(route.request().url());
    const asset = assets.get(url.pathname);
    if (offline || url.origin !== origin || !asset) {
      unexpected.push(route.request().url());
      return route.abort();
    }
    const [contentType, body] = asset;
    return route.fulfill({ contentType, body });
  });
  await page.goto(origin);
  await page.evaluate(async () => {
    const { createHost } = await import('./host.js');
    window.host = createHost({ authorize: (_, offer) => {
      if (offer.format === 'fault') throw new Error('policy fault');
      return offer.format !== 'denied';
    } });
    window.track = { results: [], signals: [], closed: [] };
    window.observer = {
      onResult: result => window.track.results.push(result),
      onSignal: signal => window.track.signals.push(signal),
      onClosed: reason => window.track.closed.push(reason),
    };
    window.spec = { format: 'example.thumbnail', ticksPerSecond: 25, capacity: 2 };
    window.start = () => { window.current = window.host.flow.open('slot', window.spec, window.observer); };
    window.addEventListener('message', event => {
      if (event.data?.type === 'napplet.hello') window.ownedPort = event.ports[0];
    });
  });
  offline = true;
  await page.context().setOffline(true);
  return unexpected;
}

export const test = base.extend({
  flow: async ({ page }, use) => {
    const unexpected = await install(page);
    const signed = signedDocument({ html: guest, required: ['flow'], optional: [] });
    async function mount(source = signed) {
      const bound = await page.evaluate(({ html, event }) => {
        const bytes = new TextEncoder().encode(html);
        window.mounted = window.host.mount('slot', document.querySelector('main'), event, bytes);
        return window.mounted.ready;
      }, source);
      expect(bound).toBe(true);
      const iframe = await page.locator('iframe').elementHandle();
      return iframe.contentFrame();
    }
    await use({ signed, mount });
    await page.evaluate(() => window.mounted?.frame.destroy());
    expect(unexpected).toEqual([]);
  },
});
export { expect };

// Exercise the exact pinned expression as a standalone binding as well as
// in the signed document. A controllable post lets us reproduce clone errors,
// refusal and task overflow without granting a guest any transport access.
export async function standaloneBinding(page) {
  const guest = new URL('../../../crates/shell/src/projection/vendor/flow.js', import.meta.url);
  await page.evaluate(async script => {
    const url = URL.createObjectURL(new Blob(['export default ', script], { type: 'text/javascript' }));
    try {
      window.createBinding = (await import(url)).default;
    } finally {
      URL.revokeObjectURL(url);
    }
  }, readFileSync(guest, 'utf8'));
}
