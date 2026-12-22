import { createHash } from 'node:crypto';
import { expect, test } from '../lib/host.mjs';

const topic = 'napplet:profile/open';

test('INC subscriptions stay independent, normalize URI fields and identify the live peer', async ({ host }) => {
  const sink = await host.open({ domains: ['inc'] });
  const receiver = await sink.frame();
  const source = await host.open({ domains: ['inc'] });
  const sender = await source.frame();

  await receiver.evaluate(topic => {
    window.events = [];
    const subscribe = () => window.napplet.inc.on(topic, receive);
    function receive(event) { window.events.push(event); }
    window.subscriptions = [subscribe(), subscribe()];
  }, topic);
  await expect.poll(sink.inspect).toMatchObject({ replies: [{ type: 'inc.subscribe.result' }] });
  await sender.evaluate(topic => window.napplet.inc.emit(topic + '?name=A+B&count=7&flag=true&value=%E2%9C%93'), topic);
  await receiver.waitForFunction(() => window.events.length === 2);
  const events = await receiver.evaluate(() => window.events);
  const payload = { name: 'A+B', count: '7', flag: 'true', value: '✓' };
  expect(events[0]).toEqual({ topic, sender: expect.any(String), payload });
  expect(events[0].sender).not.toBe('browser');
  expect(events[1]).toEqual(events[0]);

  await receiver.evaluate(() => window.subscriptions[0].close());
  await sender.evaluate(topic => window.napplet.inc.emit(topic, { nested: [true, null, 3] }), topic);
  await receiver.waitForFunction(() => window.events.length === 3);
  expect(await receiver.evaluate(() => window.events[2])).toEqual({
    topic, sender: events[0].sender, payload: { nested: [true, null, 3] },
  });
  await receiver.evaluate(() => {
    window.subscriptions[1].close();
    window.subscriptions[1].close();
  });
  await expect.poll(sink.inspect).toMatchObject({
    messages: [{ type: 'inc.subscribe', topic }, { type: 'inc.unsubscribe', topic }],
  });

  // Open from the receiver using only the attested endpoint identifier. The
  // other side installs onOpened and on after the first event was delivered.
  await receiver.evaluate(async () => {
    const channel = await window.napplet.inc.channel.open(window.events[0].sender);
    window.channel = channel;
    channel.emit({ greeting: 1 });
  });
  await expect.poll(async () => (await source.inspect()).replies.map(reply => reply.type))
    .toEqual(['inc.channel.opened', 'inc.channel.event']);
  const greeting = await sender.evaluate(() => new Promise(resolve => {
    window.napplet.inc.channel.onOpened(channel => {
      window.channel = channel;
      channel.on(event => resolve({ id: channel.id, peer: channel.peer, event }));
    });
  }));
  expect(greeting.event).toEqual({ channelId: greeting.id, sender: greeting.peer, payload: { greeting: 1 } });
  expect(await receiver.evaluate(() => window.napplet.inc.channel.list())).toEqual([
    { id: greeting.id, peer: events[0].sender },
  ]);
  await receiver.evaluate(() => {
    window.broadcast = new Promise(resolve => window.channel.on(resolve));
  });
  await sender.evaluate(() => window.napplet.inc.channel.broadcast({ greeting: 2 }));
  expect(await receiver.evaluate(() => window.broadcast)).toEqual({
    channelId: greeting.id, sender: events[0].sender, payload: { greeting: 2 },
  });
  await sender.evaluate(() => window.channel.close());
  await expect.poll(async () => (await sink.inspect()).replies.at(-1)?.type).toBe('inc.channel.closed');
  const terminal = await receiver.evaluate(() => new Promise(resolve => window.channel.onClosed(resolve)));
  expect(terminal.channelId).toBe(greeting.id);
  expect(await receiver.evaluate(() => window.napplet.inc.channel.list())).toEqual([]);

  // A host teardown reaches the surviving peer through drain_deliveries().
  const replacement = await receiver.evaluate(async () => {
    window.channel = await window.napplet.inc.channel.open(window.events[0].sender);
    return window.channel.id;
  });
  await source.destroy();
  await expect.poll(source.inspect).toMatchObject({ retired: true });
  const closed = await receiver.evaluate(() => new Promise(resolve => window.channel.onClosed(resolve)));
  expect(closed).toEqual({ channelId: replacement, reason: 'peer destroyed' });
  expect(await receiver.evaluate(() => window.napplet.inc.channel.list())).toEqual([]);
});

test('INC rejects invalid convention URIs and non-JSON values before crossing the port', async ({ host }) => {
  const mount = await host.open({ domains: ['inc'] });
  const frame = await mount.frame();
  const rejected = await frame.evaluate(async topic => {
    const { emit, channel } = window.napplet.inc;
    const cyclic = {};
    cyclic.self = cyclic;
    const invalid = [
      [topic + '?a=0&%61=1'], [topic + '?v=%xx'], [topic + '#peer'], [topic + '?v=3', {}],
      [topic, { value: NaN }], [topic, new Map()], [topic, cyclic], [topic, '✓'.repeat(350_000)],
    ];
    const results = invalid.map(args => {
      try {
        emit(...args);
        return false;
      } catch {
        return true;
      }
    });
    // This round trip follows every attempted emit on the same ordered port.
    await channel.list();
    return results;
  }, topic);
  expect(rejected).toEqual(Array(8).fill(true));
  expect((await mount.inspect()).messages).toEqual([{ type: 'inc.channel.list', id: expect.any(String) }]);
});

test('upload carries a Blob and ArrayBuffer intact to the native IPC boundary', async ({ host }) => {
  const mount = await host.open({ domains: ['upload'] });
  const frame = await mount.frame();
  await frame.evaluate(() => {
    const { upload } = window.napplet.upload;
    const bytes = Uint8Array.of(0, 1, 200, 255);
    window.uploads = Promise.all([
      upload({ data: new Blob([bytes], { type: 'image/png' }) }),
      upload({ data: bytes.buffer, mimeType: 'application/octet-stream' }),
      upload({ data: new Blob([bytes], { type: 'text/plain' }), mimeType: 'application/json' }),
    ]);
  });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(3);
  const { messages } = await mount.inspect();
  const types = ['image/png', 'application/octet-stream', 'application/json'];
  const results = await frame.evaluate(() => window.uploads);
  const digest = createHash('sha256').update(Uint8Array.of(0, 1, 200, 255)).digest('hex');
  for (const [index, message] of messages.entries()) {
    expect(message).toEqual({
      type: 'upload.upload',
      id: expect.any(String),
      request: { data: [0, 1, 200, 255], mimeType: types[index] },
    });
    expect(results[index]).toMatchObject({
      ok: true, status: 'complete', rail: 'memory', size: 4, sha256: digest, mimeType: types[index],
    });
  }
  expect(new Set(results.map(result => result.uploadId)).size).toBe(3);
  const status = await frame.evaluate(async id => {
    const { upload } = window.napplet;
    window.progress = [];
    window.listener = upload.onStatus(event => window.progress.push(event));
    const info = await upload.info();
    const status = await upload.status(id);
    return { info, status };
  }, results[0].uploadId);
  expect(Array.isArray(status.info.rails)).toBe(true);
  expect(status.status).toMatchObject({ uploadId: results[0].uploadId, status: 'complete' });
  await mount.send({ type: 'upload.status.changed', status: status.status });
  await frame.waitForFunction(() => window.progress.length);
  expect(await frame.evaluate(() => {
    window.listener.close();
    return window.progress;
  })).toEqual([status.status]);
});

test('late INC observers retain a bounded queue and one terminal record', async ({ host, page }) => {
  const mount = await host.open({ domains: ['inc'], manual: true });
  const frame = await mount.frame();
  await mount.bound();
  // Include delivery before an open acknowledgement to exercise the receiver
  // independently of the runtime's usual ordering guarantee.
  await page.evaluate(slot => {
    const { frame } = window.harness.mounts.get(slot);
    for (const channelId of ['before', 'after']) {
      const open = { type: 'inc.channel.opened', channelId, peer: 'writer' };
      if (channelId === 'after') frame.send(open);
      for (let payload = 0; payload < 33; payload++) {
        frame.send({ type: 'inc.channel.event', channelId, sender: 'writer', payload });
      }
      frame.send({ type: 'inc.channel.closed', channelId, reason: 'host' });
      if (channelId === 'before') frame.send(open);
    }
  }, mount.slot);
  await expect.poll(async () => (await mount.inspect()).messages).toEqual([
    { type: 'inc.channel.close', channelId: 'before' },
    { type: 'inc.channel.close', channelId: 'after' },
  ]);
  const results = await frame.evaluate(() => {
    const results = [];
    const subscriptions = window.napplet.inc.channel.onOpened(channel => {
      const events = [], terminal = [];
      channel.on(event => events.push(event.payload));
      channel.onClosed(event => terminal.push(event.reason));
      channel.emit('late');
      channel.close();
      results.push({ id: channel.id, events, terminal });
    });
    subscriptions.close();
    return results;
  });
  expect(results).toEqual([
    { id: 'before', events: [], terminal: ['buffer overflow'] },
    { id: 'after', events: Array.from({ length: 32 }, (_, i) => i), terminal: ['buffer overflow'] },
  ]);
});

test('a rejected INC subscription can retry and an incomplete channel identity is refused', async ({ host }) => {
  const mount = await host.open({ domains: ['inc'], manual: true });
  const frame = await mount.frame();
  await frame.evaluate(() => {
    const { inc } = window.napplet;
    window.logs = [];
    window.first = inc.on('updates', () => window.logs.push('rejected'));
    window.opened = inc.channel.open('writer').catch(error => error.message);
  });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(2);
  const [initial, open] = (await mount.inspect()).messages;
  await mount.send({ type: 'inc.subscribe.result', id: initial.id, error: 'topic rejected by ACL' });
  await mount.send({ type: 'inc.channel.open.result', id: open.id });
  expect(await frame.evaluate(() => window.opened)).toContain('missing channel identity');
  await frame.evaluate(() => {
    window.first.close();
    window.napplet.inc.on('updates', () => window.logs.push('accepted'));
  });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(3);
  const retry = (await mount.inspect()).messages[2];
  expect(retry.type).toBe('inc.subscribe');
  expect(retry.id).not.toBe(initial.id);
  await mount.send({ type: 'inc.subscribe.result', id: retry.id });
  await mount.send({ type: 'inc.event', topic: 'updates', sender: 'writer' });
  await frame.waitForFunction(() => window.logs.length);
  expect(await frame.evaluate(() => window.logs)).toEqual(['accepted']);
});
