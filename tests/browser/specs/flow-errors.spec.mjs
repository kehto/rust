import { expect, test } from '../lib/flow.mjs';

// The same invalid values and move lists must be refused at both ends.
// Keep the original buffers and outstanding interval live on every refusal.
function invalidValues() {
  const local = window.current ?? window.handle;
  const a = new ArrayBuffer(16);
  const b = new ArrayBuffer(12);
  const other = new ArrayBuffer(4);
  const detached = new ArrayBuffer(1);
  structuredClone(detached, { transfer: [detached] });
  const cyclic = {};
  cyclic.loop = cyclic;
  const channel = new MessageChannel();
  const invalid = [
    [NaN], [Infinity], [undefined], [1n], [new DataView(b)], [channel.port1],
    [cyclic], [Array(2)], [new Date()], [new Map()], [detached], [() => 5],
    [{ get secret() { throw new Error('an accessor was read'); } }],
    [[a, b], [a, a]], [[a, b], [a, other]], [a, [new Uint8Array(a)]],
    [a, [detached]], [a, null], [a, [channel.port2]],
  ];
  try {
    for (const [value, transfer] of invalid) {
      try {
        local.signal(value, { transfer });
        return 'unexpected acceptance';
      } catch (error) {
        if (error.name !== 'TypeError') return error.name;
      }
    }
    const tooDeep = Array(34).fill(null).reduce(item => ({ item }), 0);
    for (const value of [tooDeep, Array(65536).fill(0)]) {
      try {
        if (local.signal(value)) return 'over budget';
      } catch (error) {
        if (error.name !== 'RangeError') return error.name;
      }
    }
    const proxy = new Proxy({ a }, {});
    try {
      if (window.current) local.pull(1, 1, proxy, { transfer: [a] });
      else local.reply('1', proxy, { transfer: [a] });
      return 'unexpected clone';
    } catch (error) {
      if (error.name !== 'DataCloneError') return error.name;
    }
    return [a.byteLength, b.byteLength, other.byteLength, local.signal('\ud800')];
  } finally {
    channel.port1.close();
    channel.port2.close();
  }
}

test('invalid sends leave buffers attached and roll back failed clone reservations', async ({ flow, page }) => {
  const guest = await flow.mount();
  await page.evaluate(() => { start(); current.pull(1, 1, null); });
  await guest.waitForFunction(() => received.pulls.length === 1);
  expect(await page.evaluate(invalidValues)).toEqual([16, 12, 4, true]);
  expect(await guest.evaluate(invalidValues)).toEqual([16, 12, 4, true]);
  expect(await page.evaluate(() => current.outstanding)).toBe(1);
  expect(await guest.evaluate(() => handle.reply('1', null))).toBe(true);
  await page.waitForFunction(() => track.results.length === 1 && track.signals.length === 1);
  expect(await page.evaluate(() => [current.outstanding, track.signals, track.closed])).toEqual([0, ['\ud800'], []]);
});

test('reject malformed known traffic and discard unmatched results before inspecting the payload', async ({ flow, page }) => {
  await flow.mount();
  expect(await page.evaluate(() => {
    function inject(message) {
      const data = message;
      data.flowId ??= current.flowId;
      ownedPort.dispatchEvent(new MessageEvent('message', { data }));
    }
    start();
    current.pull(1, 1, 0);
    inject({ type: 'flow.future' });
    inject({ type: 'flow.pull.result', id: 'expired', get payload() { throw new Error('stale payload'); } });
    inject({ type: 'flow.close', flowId: 'other' });
    const first = [current.outstanding, track.closed.length];
    inject({ type: 'flow.pull.result', id: '1', payload: null, error: 'both' });
    for (const message of [
      { type: 'flow.pull.result', id: '1' },
      { type: 'flow.pull.result', id: '1', error: '' },
      { type: 'flow.pull.result', payload: 1 },
      { type: 'flow.pull', id: 'wrong-way' },
      { type: 'flow.signal', payload: new DataView(new ArrayBuffer(8)) },
      { type: 'flow.signal' },
      { type: 'flow.pull.result', id: '1', error: 'a'.repeat(65537) },
      { type: 'flow.signal', payload: Array(65536).fill(1) },
    ]) {
      start();
      current.pull(1, 1, 0);
      inject(message);
      inject({ type: 'flow.close' });
    }
    return { first, track };
  })).toEqual({
    first: [1, 0],
    track: { results: [], signals: [], closed: [...Array(7).fill('invalid'), 'overloaded', 'overloaded'] },
  });
});

test('failed delivery and throwing callbacks close exactly once', async ({ flow, page }) => {
  const guest = await flow.mount();
  await page.evaluate(() => {
    window.reports = [];
    globalThis.reportError = error => reports.push(error.message);
    host.flow.open('slot', { ...spec, format: 'fault' }, observer);
    observer.onSignal = () => { throw new Error('callback'); };
    observer.onClosed = reason => { track.closed.push(reason); throw new Error('consumer'); };
    start();
  });
  await guest.waitForFunction(() => received.opens.length === 1);
  expect(await guest.evaluate(() => handle.signal('result'))).toBe(true);
  await page.waitForFunction(() => track.closed.length === 1);
  expect(await page.evaluate(() => {
    start();
    const send = ownedPort.postMessage;
    ownedPort.postMessage = () => { throw new Error('broken link'); };
    const accepted = current.signal(null);
    const duplicate = current.close();
    ownedPort.postMessage = send;
    return [accepted, duplicate, track.closed, reports];
  })).toEqual([false, false, ['failed', 'failed'], ['policy fault', 'consumer', 'consumer']]);
});

test('a port message error retires a pending FLOW binding once', async ({ flow, page }) => {
  const guest = await flow.mount();
  await page.evaluate(() => {
    start();
    current.pull(1, 1, null);
  });
  await guest.waitForFunction(() => received.pulls.length === 1);
  await page.evaluate(() => ownedPort.dispatchEvent(new MessageEvent('messageerror')));
  await page.waitForFunction(() => track.closed.length === 1);
  expect(await page.evaluate(() => [current.signal('late'), track.closed])).toEqual([false, ['failed']]);
});

test('a guest port message error fails only its pending FLOW binding', async ({ flow, page }) => {
  await page.addInitScript(() => {
    const listen = MessagePort.prototype.addEventListener;
    MessagePort.prototype.addEventListener = function(type, listener, options) {
      if (type === 'messageerror') globalThis.flowErrorPort = this;
      return listen.call(this, type, listener, options);
    };
  });
  const guest = await flow.mount();
  await page.evaluate(() => {
    start();
    current.pull(1, 1, null);
  });
  await guest.waitForFunction(() => received.pulls.length === 1);
  expect(await guest.evaluate(() => {
    const buffer = new ArrayBuffer(8);
    flowErrorPort.dispatchEvent(new MessageEvent('messageerror'));
    const accepted = handle.signal(buffer, { transfer: [buffer] });
    flowErrorPort.dispatchEvent(new MessageEvent('message', {
      data: { type: 'flow.signal', flowId: handle.flowId, payload: 'late' },
    }));
    return [accepted, buffer.byteLength, received.signals];
  })).toEqual([false, 8, []]);
  await guest.waitForFunction(() => received.closed.length === 1);
  expect(await guest.evaluate(() => [received.closed, handle.reply('1', null), handle.signal('late')]))
    .toEqual([['failed'], false, false]);
});

test('a guest port close revokes its FLOW binding after the loss boundary', async ({ flow, page }) => {
  await page.addInitScript(() => {
    const listen = MessagePort.prototype.addEventListener;
    MessagePort.prototype.addEventListener = function(type, listener, options) {
      if (type === 'close') globalThis.flowClosePort = this;
      return listen.call(this, type, listener, options);
    };
  });
  const guest = await flow.mount();
  await page.evaluate(() => {
    start();
    current.pull(1, 1, null);
  });
  await guest.waitForFunction(() => received.pulls.length === 1);
  expect(await guest.evaluate(() => {
    const buffer = new ArrayBuffer(8);
    flowClosePort.dispatchEvent(new Event('close'));
    return [handle.signal(buffer, { transfer: [buffer] }), buffer.byteLength];
  })).toEqual([false, 8]);
  await guest.waitForFunction(() => received.closed.length === 1);
  expect(await guest.evaluate(() => received.closed)).toEqual(['revoked']);
});

test('local refusals preserve ownership, intervals and a shared control budget', async ({ flow, page }) => {
  await flow.mount();
  expect(await page.evaluate(() => {
    // Freeze the test host clock at one signal window without wall-time races.
    const real = Date.now;
    let now = 2000;
    Date.now = () => now;
    try {
      const bad = host.flow.open('slot', { ...spec, format: '😀'.repeat(2049) }, observer);
      start();
      const buffer = new ArrayBuffer(32);
      const invalid = [[-1, 1], [1, 0], [1.5, 1], [Number.MAX_SAFE_INTEGER, 1]];
      const requests = invalid.map(([a, b]) => current.pull(a, b, buffer, { transfer: [buffer] }));
      const post = ownedPort.postMessage;
      const signals = [];
      ownedPort.postMessage = message => signals.push(message.type);
      for (let i = 0; i < 4096; i++) current.signal(null);
      const kept = current.signal(buffer, { transfer: [buffer] });
      const bytes = buffer.byteLength;
      ownedPort.postMessage = post;
      const id = current.pull(0, 1, null);
      now += 1000;
      const accepted = current.signal(buffer, { transfer: [buffer] });
      return [bad, requests, signals.length, kept, bytes, id, accepted, buffer.byteLength];
    } finally {
      Date.now = real;
    }
  })).toEqual([null, [null, null, null, null], 4096, false, 32, '1', true, 0]);
});

test('a failed or duplicate mount releases its own registration only', async ({ flow, page }) => {
  await flow.mount();
  expect(await page.evaluate(async ({ html, event }) => {
    const bytes = new TextEncoder().encode(html);
    const container = document.querySelector('main');
    let invalid = 0;
    for (const [id, parent] of [['', container], ['unknown', document.createElement('main')]]) {
      try {
        host.mount(id, parent, event, bytes);
      } catch (error) {
        if (error instanceof TypeError) invalid++;
      }
    }
    const duplicate = host.mount('slot', container, event, bytes);
    const ready = await duplicate.ready;
    start();
    return [invalid, ready, document.querySelectorAll('iframe').length, current.signal(null)];
  }, flow.signed)).toEqual([2, false, 1, true]);
});

test('unclaimed port attachments are closed and embedded ports are invalid values', async ({ flow, page }) => {
  await flow.mount();
  expect(await page.evaluate(() => {
    start();
    let retired = 0;
    for (const embedded of [false, true]) {
      const { port1, port2 } = new MessageChannel();
      const close = port1.close.bind(port1);
      port1.close = () => { retired++; close(); };
      const payload = embedded ? { port: port1 } : 'control';
      const data = { type: 'flow.signal', flowId: current.flowId, payload };
      ownedPort.dispatchEvent(new MessageEvent('message', { data, ports: [port1] }));
      port2.close();
    }
    return [retired, track.signals, track.closed];
  })).toEqual([2, ['control'], ['invalid']]);
});
