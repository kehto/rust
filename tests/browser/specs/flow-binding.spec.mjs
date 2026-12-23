import { expect, standaloneBinding, test } from '../lib/flow.mjs';

test('a late subscriber sees only outstanding work and closure remains observable', async ({ page }) => {
  await standaloneBinding(page);
  expect(await page.evaluate(() => {
    const posted = [];
    const seen = [];
    const binding = createBinding(message => { posted.push(message); });
    const send = (type, fields) => binding.receive({ type, flowId: 'v', ...fields });
    send('flow.opened', { format: 'example.thumbnail', capacity: 2, ticksPerSecond: 25 });
    send('flow.pull', { id: 'a', start: 5, length: 1, payload: 0 });
    send('flow.pull', { id: 'b', start: 4, length: 2, payload: null });
    send('flow.cancel', { pullId: 'a', reason: 'cancelled' });
    send('flow.signal', { payload: 'early' });
    let current;
    const stop = binding.api.onOpened(handle => { current = handle; });
    stop();
    current.onPull(({ id }) => seen.push(id));
    current.onSignal(value => seen.push(value));
    globalThis.reportError = error => seen.push(error.message);
    const off = current.onSignal(() => { throw new Error('listener failure'); });
    const offSecond = current.onSignal(() => seen.push('next'));
    send('flow.signal', { payload: 'now' });
    off();
    offSecond();
    const replied = [current.reply('a', 1), current.reply('b', 2)];
    send('flow.closed', { reason: 'overloaded' });
    send('flow.signal', { payload: 'late' });
    current.onClosed(reason => seen.push(reason))();
    binding.dispose();
    return { seen, replied, posted };
  })).toEqual({
    seen: ['b', 'early', 'now', 'listener failure', 'next', 'overloaded'],
    replied: [false, true], posted: [{ type: 'flow.pull.result', flowId: 'v', id: 'b', payload: 2 }],
  });
});

test('direction, interval, validation and cancellation failures end only the named flow', async ({ page }) => {
  await standaloneBinding(page);
  expect(await page.evaluate(() => {
    const closes = [];
    const reasons = [];
    const binding = createBinding(message => { closes.push(message.flowId); });
    binding.api.onOpened(handle => handle.onClosed(reason => reasons.push(reason)));
    const offer = { type: 'flow.opened', format: 'x', capacity: 1, ticksPerSecond: 1 };
    binding.receive({ ...offer, flowId: 'bad', capacity: 0 });
    const faults = [
      { type: 'flow.opened' }, { type: 'flow.pull', start: 1, length: 0 },
      { type: 'flow.pull', id: 'work', start: 1, length: 1, payload: new Map() },
      { type: 'flow.cancel', pullId: 'none', reason: 'unknown' },
      { type: 'flow.closed', reason: 'wrong' },
      { type: 'flow.signal', payload: NaN },
    ];
    faults.forEach((fault, i) => {
      const flowId = String(i);
      binding.receive({ ...offer, flowId });
      binding.receive({ ...fault, flowId });
      binding.receive({ type: 'flow.closed', reason: 'closed', flowId });
    });
    binding.receive({ ...offer, flowId: 'end' });
    binding.dispose();
    binding.dispose();
    return { closes, reasons };
  })).toEqual({ closes: ['bad', '0', '1', '2', '3', '4', '5'], reasons: [...Array(6).fill('invalid'), 'revoked'] });
});

test('a refused move retains ownership and a broken transport ends the guest binding', async ({ page }) => {
  await standaloneBinding(page);
  expect(await page.evaluate(() => {
    const events = [];
    let state = 'refuse';
    const binding = createBinding(message => {
      if (message.type === 'flow.close') events.push(message.type);
      if (state === 'refuse') return false;
      if (state === 'clone') throw new DOMException('clone', 'DataCloneError');
      throw new Error('transport failed');
    });
    let handle;
    binding.api.onOpened(value => { handle = value; });
    binding.receive({ flowId: 'f', type: 'flow.opened', format: 'x', ticksPerSecond: 1, capacity: 1 });
    binding.receive({ flowId: 'f', type: 'flow.pull', id: 'k', start: 1, length: 1, payload: null });
    handle.onClosed(reason => events.push(reason));
    const a = new ArrayBuffer(16);
    const send = () => handle.reply('k', a, { transfer: [a] });
    events.push(send());
    state = 'clone';
    try { send(); } catch (error) { events.push(error.name); }
    state = 'broken';
    events.push(send(), a.byteLength);
    return events;
  })).toEqual([false, 'DataCloneError', 'flow.close', 'failed', false, 16]);
});

test('a bounded task batch overloads affected flows and keeps independent signals ordered', async ({ page }) => {
  await standaloneBinding(page);
  expect(await page.evaluate(() => {
    const tasks = [];
    const events = [];
    const binding = createBinding(message => events.push('close-' + message.flowId), task => tasks.push(task));
    binding.api.onOpened(handle => {
      handle.onSignal(value => events.push(value));
      handle.onClosed(reason => events.push(reason));
    });
    const offer = { type: 'flow.opened', format: 'x', capacity: 1, ticksPerSecond: 1 };
    binding.receive({ ...offer, flowId: 'a' });
    binding.receive({ ...offer, flowId: 'b' });
    binding.receive({ type: 'flow.signal', flowId: 'a', payload: 'first' });
    for (let i = 0; i < 1024; i++) {
      binding.receive({ type: 'flow.signal', flowId: 'b', payload: i });
    }
    binding.receive({ ...offer, flowId: 'c' });
    const count = tasks.length;
    tasks.shift()();
    binding.receive({ type: 'flow.signal', flowId: 'a', payload: 'last' });
    tasks.shift()();
    return { events, count };
  })).toEqual({ events: ['first', 'close-b', 'overloaded', 'close-c', 'last'], count: 1 });
});

test('deferred terminal records survive failed disposal and retire overflow records', async ({ page }) => {
  await standaloneBinding(page);
  expect(await page.evaluate(() => {
    const tasks = [];
    const events = [];
    const sent = [];
    const binding = createBinding(message => sent.push(message), task => tasks.push(task));
    let active;
    binding.api.onOpened(handle => {
      active = handle;
      handle.onClosed(reason => events.push(reason));
    });
    const offer = { type: 'flow.opened', flowId: 'active', format: 'x', capacity: 1, ticksPerSecond: 1 };
    binding.receive(offer);
    tasks.shift()();
    binding.receive({ type: 'flow.signal', flowId: 'active', payload: 0 });
    binding.receive({ type: 'flow.closed', flowId: 'active', reason: 'overloaded' });
    for (let index = 1; index < 1023; index++) binding.receive({ type: 'flow.signal', flowId: 'active', payload: index });
    binding.receive({ type: 'flow.signal', flowId: 'active', payload: 1023 });
    binding.receive({ type: 'flow.closed', flowId: 'active', reason: 'failed' });
    binding.receive({ ...offer, flowId: 'overflow' });
    binding.receive({ type: 'flow.closed', flowId: 'overflow', reason: 'revoked' });
    binding.dispose('failed');
    tasks.shift()();
    const late = [];
    active.onClosed(reason => late.push(reason));
    return { events, late, sent };
  })).toEqual({ events: ['overloaded'], late: ['overloaded'], sent: [] });
});
