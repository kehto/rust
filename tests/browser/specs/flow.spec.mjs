import { expect, test } from '../lib/flow.mjs';

test('the offline Wasm host binds a verified processor and settles work on the original port', async ({ flow, page }) => {
  await expect(flow.mount({ ...flow.signed, html: flow.signed.html + ' ' })).rejects.toThrow();
  const guest = await flow.mount();
  expect(await page.evaluate(() => {
    const missing = host.flow.open('unknown', spec, observer);
    const denied = host.flow.open('slot', { ...spec, format: 'denied' }, observer);
    start();
    return [missing, denied, current.format, current.capacity, current.ticksPerSecond,
      current.pull(25, 1, null), current.pull(25, 1, { size: 2 }), current.pull(5, 1, null)];
  })).toEqual([null, null, 'example.thumbnail', 2, 25, '1', '2', null]);
  await guest.waitForFunction(() => received.pulls.length === 2);
  expect(await guest.evaluate(() => [
    handle.fail('2', 'unavailable'), handle.reply('2', 4), handle.reply('1', null),
    Object.isFrozen(napplet.flow), Object.isFrozen(handle), Object.keys(napplet),
  ])).toEqual([true, false, true, true, true, ['flow']]);
  await page.waitForFunction(() => track.results.length === 2);
  expect(await page.evaluate(() => [track.results, current.outstanding])).toEqual([
    [{ id: '2', error: 'unavailable' }, { id: '1', payload: null }], 0,
  ]);
  expect(await page.evaluate(() => {
    const id = current.pull(5, 2, 0);
    return [current.cancel(id, 'expired'), current.cancel(id), current.outstanding];
  })).toEqual([true, false, 0]);
  await guest.waitForFunction(() => received.cancellations.length === 1);
  expect(await guest.evaluate(() => [received.cancellations, handle.reply('3', 1)])).toEqual([
    [{ pullId: '3', reason: 'expired' }], false,
  ]);
  expect(await page.evaluate(() => [current.close(), current.close()])).toEqual([true, false]);
  await guest.waitForFunction(() => received.closed.length === 1);
  expect(await guest.evaluate(() => [received.closed, received.ports.some(Boolean)])).toEqual([['closed'], false]);
});

test('a transfer list moves both selected stores and snapshots the remaining one', async ({ flow, page }) => {
  const guest = await flow.mount();
  expect(await page.evaluate(() => {
    start();
    const first = new Uint16Array([257]);
    const second = new Uint8Array([9]);
    const retained = new Uint8Array([4]);
    const id = current.pull(1, 1, { first, second, retained }, { transfer: [second.buffer, first.buffer] });
    retained[0] = 8;
    return [id, first.byteLength, second.byteLength, retained[0]];
  })).toEqual(['1', 0, 0, 8]);
  await guest.waitForFunction(() => received.pulls.length === 1);
  expect(await guest.evaluate(() => {
    const { id, payload } = received.pulls[0];
    const { first, second, retained } = payload;
    const sent = handle.reply(id, payload, { transfer: [first.buffer, second.buffer] });
    retained[0] = 6;
    return [sent, first.byteLength, second.byteLength, retained[0]];
  })).toEqual([true, 0, 0, 6]);
  await page.waitForFunction(() => track.results.length === 1);
  expect(await page.evaluate(() => {
    const { first, second, retained } = track.results[0].payload;
    return [first[0], second[0], retained[0], current.outstanding];
  })).toEqual([257, 9, 4, 0]);
});

test('single-recipient moves preserve backing stores and offsets in both directions', async ({ flow, page }) => {
  const guest = await flow.mount();
  expect(await page.evaluate(() => {
    start();
    const create = () => {
      const buffer = new ArrayBuffer(1200000);
      const samples = new Float32Array(buffer, 12, 4);
      const words = new Uint32Array(buffer, 12, 4);
      words.set([0x7fc00007, 0x80000000, 0x3f800000, 0x00000001]);
      return { samples, words, again: samples, buffer, list: [samples, null, false, 1, 'ø\n😀'] };
    };
    const first = create();
    const second = create();
    const a = current.pull(1, 1, first, { transfer: [] });
    first.words[0] = 0;
    const b = current.pull(2, 1, second, { transfer: [second.buffer] });
    const full = current.pull(3, 1, first, { transfer: [first.buffer] });
    const control = new BigInt64Array([1n, -5n]);
    const accepted = current.signal(control, { transfer: [control.buffer] });
    return [a, b, full, first.buffer.byteLength, second.buffer.byteLength, accepted, control.byteLength];
  })).toEqual(['1', '2', null, 1200000, 0, true, 0]);
  await guest.waitForFunction(() => received.pulls.length === 2 && received.signals.length === 1);
  expect(await guest.evaluate(() => {
    const { id, payload } = received.pulls[0];
    const { samples, words, buffer, again, list } = payload;
    const typed = [samples instanceof Float32Array, samples.byteOffset, samples.length,
      samples.buffer === words.buffer && words.buffer === buffer, samples === again && list[0] === samples,
      ...words, received.pulls[1].payload.words[0]];
    const returned = handle.reply(id, payload, { transfer: [buffer] });
    const [control] = received.signals;
    const signaled = handle.signal({ control }, { transfer: [control.buffer] });
    return [typed, returned, buffer.byteLength, signaled, control.byteLength];
  })).toEqual([[true, 12, 4, true, true, 0x7fc00007, 0x80000000, 0x3f800000, 1, 0x7fc00007], true, 0, true, 0]);
  await page.waitForFunction(() => track.results.length === 1 && track.signals.length === 1);
  expect(await page.evaluate(() => {
    const { samples, words, buffer, again } = track.results[0].payload;
    const { control } = track.signals[0];
    return [samples === again, samples.buffer === buffer, samples.byteOffset, words[0],
      control instanceof BigInt64Array, Array.from(control, String), current.outstanding];
  })).toEqual([true, true, 12, 0x7fc00007, true, ['1', '-5'], 1]);
  expect(await guest.evaluate(() => [handle.close(), handle.close(), handle.reply('2', null)])).toEqual([true, false, false]);
  await page.waitForFunction(() => track.closed.length === 1);
  expect(await page.evaluate(() => [current.outstanding, track.closed])).toEqual([0, ['closed']]);
});

test('policy revocation retires the exact mount without reviving an old handle', async ({ flow, page }) => {
  await flow.mount();
  expect(await page.evaluate(() => {
    start();
    window.old = current;
    old.pull(1, 1, null);
    mounted.revoke();
    mounted.revoke();
    return [track.closed, old.outstanding, old.signal(null), old.pull(0, 1, null), old.cancel('1')];
  })).toEqual([['revoked'], 0, false, null, false]);
  const replacement = await flow.mount();
  expect(await page.evaluate(() => {
    start();
    return [old.close(), old.signal(1), current.signal({ live: true })];
  })).toEqual([false, false, true]);
  await replacement.waitForFunction(() => received.signals.length === 1);
  expect(await replacement.evaluate(() => [received.signals, received.pulls])).toEqual([[{ live: true }], []]);
});

test('operation-shaped records stay inert offline, including results and errors', async ({ flow, page }) => {
  const guest = await flow.mount();
  const data = {
    type: 'relay.publish', event: { type: 'signer.signEvent', kind: 1 },
    fetch: { type: 'resource.bytes', url: 'https://unavailable.invalid/data' },
  };
  await page.evaluate(value => {
    window.calls = [];
    window.fetch = () => calls.push('fetch');
    window.WebSocket = class { constructor() { calls.push('relay'); } };
    window.nostr = { signEvent: () => calls.push('sign') };
    spec.format = value.fetch.url;
    start();
    current.signal(value);
    current.pull(1, 2, value);
    current.pull(2, 3, null);
  }, data);
  await guest.waitForFunction(() => received.pulls.length === 2 && received.signals.length === 1);
  expect(await guest.evaluate(() => {
    const { payload } = received.pulls[0];
    handle.signal(received.signals[0]);
    handle.reply('1', payload);
    handle.fail('2', payload.fetch.url);
    return [received.signals[0], payload];
  })).toEqual([data, data]);
  await page.waitForFunction(() => track.results.length === 2 && track.signals.length === 1);
  expect(await page.evaluate(() => {
    current.cancel(current.pull(0, 1, null));
    current.close();
    return [track, calls];
  })).toEqual([{
    results: [{ id: '1', payload: data }, { id: '2', error: data.fetch.url }],
    signals: [data], closed: ['closed'],
  }, []]);
});

test('chaining requires a fresh host pull on the second authenticated processor', async ({ flow, page }) => {
  const first = await flow.mount();
  expect(await page.evaluate(async ({ html, event }) => {
    const bytes = new TextEncoder().encode(html);
    window.second = host.mount('other', document.querySelector('main'), event, bytes);
    if (!await second.ready) return false;
    start();
    window.next = host.flow.open('other', spec, observer);
    return current.pull(1, 1, null);
  }, flow.signed)).toBe('1');
  const sibling = await (await page.locator('iframe').last().elementHandle()).contentFrame();
  await first.waitForFunction(() => received.pulls.length === 1);
  expect(await first.evaluate(() => {
    const values = new Uint16Array([5, 6]);
    const payload = { target: 'other', type: 'flow.pull', values };
    handle.signal({ type: 'flow.signal', target: 'other', payload: 3 });
    return handle.reply('1', payload, { transfer: [values.buffer] });
  })).toBe(true);
  await page.waitForFunction(() => track.results.length === 1 && track.signals.length === 1);
  expect(await page.evaluate(() => next.signal('barrier'))).toBe(true);
  await sibling.waitForFunction(() => received.signals.length === 1);
  expect(await sibling.evaluate(() => [received.signals, received.pulls])).toEqual([['barrier'], []]);
  expect(await page.evaluate(() => {
    const { values } = track.results[0].payload;
    const id = next.pull(9, 2, values, { transfer: [values.buffer] });
    return [id, values.byteLength, current.outstanding, next.outstanding];
  })).toEqual(['1', 0, 0, 1]);
  await sibling.waitForFunction(() => received.pulls.length === 1);
  expect(await sibling.evaluate(() => {
    const [{ start, length, payload }] = received.pulls;
    return [start, length, payload instanceof Uint16Array, ...payload];
  })).toEqual([9, 2, true, 5, 6]);
  await page.evaluate(() => second.revoke());
});
