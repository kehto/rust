import { expect, test } from '../lib/host.mjs';

const typed = { domains: ['inc'], typedIncLimit: 2 << 20 };

async function subscribe(host) {
  const mount = await host.open(typed);
  const frame = await mount.frame();
  await frame.evaluate(() => {
    window.samples = [];
    window.terminal = [];
    window.events = [];
    window.napplet.inc.on('series', event => {
      window.sender = event.sender;
      if (event.payload == null) {
        window.events.push(Object.hasOwn(event, 'payload') ? 'null' : 'absent');
        return;
      }
      const { series: [view, alias, raw] } = event.payload;
      window.events.push({
        typed: view instanceof Float32Array,
        offset: view.byteOffset,
        length: view.length,
        aliases: view === alias && raw.buffer === view.buffer,
        bits: [...raw],
      });
      raw.fill(0);
    });
  });
  await expect.poll(mount.inspect).toMatchObject({ replies: [{ type: 'inc.subscribe.result' }] });
  return frame;
}

async function connect(frame) {
  return frame.evaluate(async () => {
    const channel = await window.napplet.inc.channel.open(window.sender);
    channel.on(({ payload }) => {
      const view = payload.sample;
      window.samples.push([view instanceof Float32Array, view.length, view[0], view.at(-1)]);
    });
    channel.onClosed(({ reason }) => window.terminal.push(reason));
    return channel.id;
  });
}

test('typed topics and channels preserve full structured clones through authenticated Rust routing', async ({ host }) => {
  const first = await subscribe(host);
  const second = await subscribe(host);
  const source = await host.open(typed);
  const sender = await source.frame();
  await sender.evaluate(() => {
    const { inc } = window.napplet;
    window.channels = new Map();
    window.terminal = [];
    inc.channel.onOpened(channel => {
      window.channels.set(channel.id, channel);
      channel.onClosed(event => window.terminal.push(event));
    });
    const bits = new Uint32Array([0, 0x80000000, 0x7fc00045, 0x3f800000]);
    const view = new Float32Array(bits.buffer, 4, 3);
    inc.emit('series', { series: [view, view, bits] });
    bits.fill(0);
    inc.emit('series');
    inc.emit('series', null);
  });
  for (const peer of [first, second]) {
    await peer.waitForFunction(() => window.events.length === 3);
    expect(await peer.evaluate(() => window.events)).toEqual([
      { typed: true, offset: 4, length: 3, aliases: true, bits: [0, 0x80000000, 0x7fc00045, 0x3f800000] },
      'absent', 'null',
    ]);
  }
  const one = await connect(first);
  const two = await connect(second);
  await sender.waitForFunction(() => window.channels.size === 2);
  await sender.evaluate(() => {
    const sample = new Float32Array(300000);
    for (const n of [1, 2]) {
      sample[0] = n;
      sample[sample.length - 1] = -n;
      window.napplet.inc.channel.broadcast({ sample });
    }
    sample.fill(0);
  });
  for (const peer of [first, second]) {
    await peer.waitForFunction(() => window.samples.length === 2);
    expect(await peer.evaluate(() => window.samples)).toEqual([[true, 300000, 1, -1], [true, 300000, 2, -2]]);
  }
  // The visible range is tiny. Structured clone still copies its entire backing store.
  await sender.evaluate(id => window.channels.get(id).emit(new Uint8Array(2 << 20).subarray(1, 2)), one);
  await first.waitForFunction(() => window.terminal.length === 1);
  await sender.waitForFunction(() => window.terminal.length === 1);
  expect(await first.evaluate(() => window.terminal)).toEqual(['delivery failed']);
  expect(await sender.evaluate(() => window.terminal)).toEqual([{ channelId: one, reason: 'delivery failed' }]);
  expect(await sender.evaluate(async () => (await window.napplet.inc.channel.list()).map(c => c.id))).toEqual([two]);
  expect((await source.inspect()).messages.every(message => !Object.hasOwn(message, 'payload'))).toBe(true);
  await source.destroy();
  await second.waitForFunction(() => window.terminal.length === 1);
  expect(await second.evaluate(() => window.terminal)).toEqual(['peer destroyed']);
});

test('typed opt-in rejects excluded values and oversized topics on the sending side', async ({ host }) => {
  const mount = await host.open({ ...typed, typedIncLimit: 16 });
  const frame = await mount.frame();
  const rejected = await frame.evaluate(async () => {
    const { inc } = window.napplet;
    const view = new Uint8Array(13);
    const invalid = [view.subarray(0, 1), new DataView(view.buffer), view.buffer, { bad: '\udfff' }];
    const results = invalid.map(value => {
      try {
        inc.emit('series', value);
        return false;
      } catch (error) {
        return error.name;
      }
    });
    await inc.channel.list();
    return results;
  });
  expect(rejected).toEqual(['RangeError', 'TypeError', 'TypeError', 'TypeError']);
  expect((await mount.inspect()).messages).toEqual([{ type: 'inc.channel.list', id: expect.any(String) }]);
  const strict = await host.open({ domains: ['inc'] });
  const plain = await strict.frame();
  await expect(plain.evaluate(() => window.napplet.inc.emit('series', new Float32Array(1)))).rejects.toThrow();
});

test('trusted adapters discard unbound fields and remeasure views in the parent and a worker', async ({ host, page }) => {
  const adapter = await host.command({ op: 'incScript' });
  await page.route('https://kehto.test/inc-worker.js', route => route.fulfill({
    contentType: 'text/javascript',
    body: adapter + '\nself.onmessage = ({data}) => self.postMessage(prepareIncMessage(data));',
  }), { times: 1 });
  const result = await page.evaluate(async () => {
    const { prepareIncMessage } = await import('/inc.js');
    const chunk = { x: [new Float32Array(8)] };
    const message = {
      type: 'inc.channel.emit', channelId: 'live', payload: [chunk, chunk],
      sender: 'forged', target: 'other', payloadBytes: 0, payloadHandle: 'untrusted',
    };
    const invalid = [
      [message, 0], [{ type: 'inc.channel.event' }], [{ type: 'inc.emit', topic: 4 }],
      [{ type: 'inc.channel.list', id: 'list', payload: null }],
    ];
    const rejected = invalid.map(args => {
      try {
        prepareIncMessage(...args);
        return false;
      } catch (error) {
        return error.name;
      }
    });
    const worker = new Worker('/inc-worker.js', { type: 'module' });
    try {
      const prepared = await new Promise((resolve, reject) => {
        worker.onerror = event => reject(new Error(event.message));
        worker.onmessage = event => resolve(event.data);
        worker.postMessage(message);
      });
      const main = prepareIncMessage(message);
      return {
        rejected, envelope: prepared.envelope, size: prepared.payloadBytes,
        sameSize: prepared.payloadBytes === main.payloadBytes,
        typed: prepared.payload[0].x[0] instanceof Float32Array,
        shared: prepared.payload[0] === prepared.payload[1],
      };
    } finally {
      worker.terminate();
    }
  });
  expect(result).toEqual({
    rejected: ['RangeError', 'TypeError', 'TypeError', 'TypeError'],
    envelope: { type: 'inc.channel.emit', channelId: 'live' },
    size: '[{"x":[null]},{"x":[null]}]'.length + 32, sameSize: true, typed: true, shared: true,
  });
});
