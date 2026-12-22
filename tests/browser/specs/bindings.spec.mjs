import { expect, probe, signedDocument, test } from '../lib/host.mjs';

test('one hello and one ready suffice even with asynchronous host admission', async ({ host }) => {
  const pending = await host.prepare();
  const read = { type: 'storage.get', id: 'unsigned', key: 'name' };
  await expect(host.command({ op: 'message', slot: pending.slot, message: read })).resolves.toEqual([]);
  const doc = await host.prepare({ domains: ['shell', 'storage'] });
  const mount = await host.mount(doc, { hold: true });
  const frame = await mount.frame();
  await expect.poll(mount.inspect).toMatchObject({ hellos: 1, accepted: false });
  expect(await frame.evaluate(() => window.discovery)).toEqual({ services: [], storage: true, unknown: false });
  await frame.evaluate(() => { window.early = window.napplet.storage.getItem('name'); });
  expect((await mount.inspect()).messages).toEqual([]);
  expect(await mount.send({ type: 'shell.init', capabilities: { domains: [] }, services: [] })).toBe(false);

  await mount.resume();
  const env = await frame.evaluate(() => window.ready);
  expect([...env.capabilities.domains].sort()).toEqual(['shell', 'storage']);
  expect(await frame.evaluate(() => window.early)).toBeNull();
  const trace = await mount.inspect();
  expect(trace.windowMessages).toEqual([{ data: { type: 'napplet.hello' }, ports: 1, closed: 0 }]);
  expect(trace.messages).toEqual([
    { type: 'shell.ready' },
    { type: 'storage.get', id: expect.any(String), key: 'name' },
  ]);
  expect(trace.replies).toEqual([
    { type: 'shell.init', ...env },
    { type: 'storage.get.result', id: trace.messages[1].id, value: null },
  ]);
  await expect(host.command({ op: 'message', slot: doc.slot, message: { type: 'shell.ready' } }))
    .resolves.toEqual([]);
  expect(await frame.evaluate(async () => {
    const shell = window.napplet.shell;
    shell.onReady(env => window.readyEvents.push(env));
    return { calls: [await shell.ready(), await shell.ready()], events: window.readyEvents };
  })).toEqual({ calls: [env, env], events: [env, env] });
  expect((await mount.inspect()).messages).toHaveLength(2);
});

test('only the first port environment is retained and theme works before it arrives', async ({ host }) => {
  const mount = await host.open({ domains: ['shell', 'theme'], manual: true });
  const frame = await mount.frame();
  await mount.bound();
  // Both the genuine parent Window and the child Window are wrong carriers.
  const forged = { type: 'shell.init', capabilities: { domains: ['storage'] }, services: ['forged'] };
  await mount.element.evaluate((iframe, data) => iframe.contentWindow.postMessage(data, '*'), forged);
  await frame.evaluate(data => {
    window.postMessage(data, '*');
    window.theme = window.napplet.theme.get();
  }, forged);
  await expect.poll(mount.inspect).toMatchObject({ messages: [{ type: 'shell.ready' }, { type: 'theme.get' }] });
  const id = (await mount.inspect()).messages[1].id;
  const theme = { colors: { background: '#ffffff', text: '#333333', primary: '#0066cc' } };
  await mount.send({ type: 'theme.get.result', id, theme });
  expect(await frame.evaluate(() => window.theme)).toEqual(theme);
  expect(await frame.evaluate(() => window.readyEvents)).toEqual([]);
  const env = { capabilities: { domains: ['shell', 'theme'] }, services: ['theme'] };
  await mount.send({ type: 'shell.init', ...env });
  await mount.send(forged);
  // A second correlated operation is a delivery barrier for the duplicate init.
  await frame.evaluate(() => { window.nextTheme = window.napplet.theme.get(); });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(3);
  const nextId = (await mount.inspect()).messages[2].id;
  await mount.send({ type: 'theme.get.result', id: nextId, theme });
  expect(await frame.evaluate(async () => {
    await window.nextTheme;
    const { shell } = window.napplet;
    return [await shell.ready(), window.readyEvents, shell.services, shell.supports('storage')];
  })).toEqual([env, [env], ['theme'], false]);
});

test('storage is usable without shell, scoped by verified publisher, artifact and instance', async ({ host }) => {
  const one = await (await host.open({ window: 'one' })).frame();
  expect(await one.evaluate(() => window.classic.domains)).toEqual(['storage']);
  await one.evaluate(async () => {
    const { storage } = window.napplet;
    await storage.setItem('name', 'shared');
    await storage.instance.setItem('name', 'private');
  });
  const read = () => Promise.all([
    window.napplet.storage.getItem('name'), window.napplet.storage.instance.getItem('name'),
  ]);
  expect(await one.evaluate(read)).toEqual(['shared', 'private']);
  const two = await (await host.open({ window: 'two' })).frame();
  expect(await two.evaluate(read)).toEqual(['shared', null]);
  for (const variant of [{ publisher: 1 }, { html: probe + '\n' }, { kind: 15129 }, { kind: 5129 }]) {
    const other = await (await host.open({ signed: signedDocument(variant) })).frame();
    expect(await other.evaluate(read)).toEqual([null, null]);
  }
  expect(await two.evaluate(async () => {
    const { storage } = window.napplet;
    const before = await storage.keys();
    await storage.removeItem('name');
    return [before, await storage.keys()];
  })).toEqual([['name'], []]);
  expect(await one.evaluate(read)).toEqual([null, 'private']);
});

test('the retained port stays private when the applet mutates browser prototypes', async ({ host }) => {
  const mount = await host.open({ domains: ['storage', 'theme'] });
  const frame = await mount.frame();
  // Read only data descriptors on Window. Walk the injected namespace without
  // invoking host getters or traversing unrelated browser object graphs.
  const reachable = await frame.evaluate(() => {
    const seen = new WeakSet();
    function scan(object) {
      if (object instanceof MessagePort) return true;
      if (!object || !['object', 'function'].includes(typeof object) || seen.has(object)) return false;
      seen.add(object);
      return Reflect.ownKeys(object).some(key => scan(Object.getOwnPropertyDescriptor(object, key)?.value));
    }
    const global = Reflect.ownKeys(window).some(key =>
      Object.getOwnPropertyDescriptor(window, key)?.value instanceof MessagePort);
    const channel = new MessageChannel();
    const detects = scan({ nested: { port: channel.port1 } });
    channel.port1.close();
    channel.port2.close();
    return { global, namespace: scan(window.napplet), detects };
  });
  expect(reachable).toEqual({ global: false, namespace: false, detects: true });

  const value = await frame.evaluate(async () => {
    window.observed = [];
    MessagePort.prototype.postMessage = function () {
      window.observed.push('replaced postMessage reached');
      throw new Error('Unbound postMessage');
    };
    const data = Object.getOwnPropertyDescriptor(MessageEvent.prototype, 'data');
    Object.defineProperty(MessageEvent.prototype, 'data', {
      get() {
        if (this.target instanceof MessagePort) window.observed.push('real event target');
        return data.get.call(this);
      },
    });
    window.napplet.theme.onChanged(() => {
      if (window.event?.target instanceof MessagePort) window.observed.push('legacy target');
      window.delivered = true;
    });
    return window.napplet.storage.getItem('unassigned');
  });
  expect(value).toBeNull();
  const theme = { colors: { background: '#ffffff', text: '#333333', primary: '#0066cc' } };
  expect(await mount.send({ type: 'theme.changed', theme })).toBe(true);
  await frame.waitForFunction(() => window.delivered);
  expect(await frame.evaluate(() => window.observed)).toEqual([]);
});

test('a signed optional domain still requires an independent host grant', async ({ host }) => {
  const signed = signedDocument({ optional: ['shell', 'storage'] });
  const limited = await host.open({ signed, domains: ['shell'] });
  const frame = await limited.frame();
  expect(await frame.evaluate(async () => {
    const env = await window.napplet.shell.ready();
    return [window.classic.domains, env.capabilities.domains, window.napplet.shell.supports('storage')];
  })).toEqual([['shell'], ['shell'], false]);
  // Send directly at the trusted-host boundary to check enforcement even
  // if a caller manufactures a request without the injected facade.
  for (const message of [
    { type: 'storage.set', id: 'denied', key: 'name', value: 'forged' },
    { type: 'shell.init', capabilities: { domains: ['storage'] }, services: [] },
    { type: 'unknown.request', id: 'unknown' },
  ]) {
    await expect(host.command({ op: 'message', slot: limited.slot, message })).resolves.toEqual([]);
  }
  const enabled = await host.open({ signed, domains: ['storage'] });
  const storage = await enabled.frame();
  expect(await storage.evaluate(() => window.napplet.storage.getItem('name'))).toBeNull();
});

test('reassigning the namespace cannot add grants or replace protected adapters', async ({ host }) => {
  const mount = await host.open({ domains: ['shell', 'inc', 'storage', 'identity', 'theme'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { shell, identity, theme, inc } = window.napplet;
    const forged = { getPublicKey: () => 'forged' };
    const configurable = { configurable: true, enumerable: true, writable: true };
    window.napplet.authority = forged;
    window.napplet.identity = forged;
    Object.defineProperty(window.napplet, 'theme', { value: forged, ...configurable });
    Object.defineProperty(window.napplet, 'storage', { value: forged, ...configurable });
    delete window.napplet.shell;
    delete window.napplet.storage;
    const afterDelete = Object.keys(window.napplet).sort();
    window.napplet = { authority: forged, identity: forged, inc: { emit: 'forged', extension: 1 } };
    const current = window.napplet;
    return {
      afterDelete, restored: Object.keys(current).sort(),
      preserved: current.shell === shell && current.identity === identity && current.theme === theme,
      method: current.inc.emit === inc.emit, extension: current.inc.extension,
      unavailable: !current.shell.supports('authority'),
      pubkey: await current.identity.getPublicKey(),
    };
  });
  expect(result).toEqual({
    afterDelete: ['identity', 'inc', 'shell', 'theme'],
    restored: ['identity', 'inc', 'shell', 'storage', 'theme'],
    preserved: true, method: true, extension: 1, unavailable: true,
    pubkey: expect.stringMatching(/^[0-9a-f]{64}$/),
  });
  expect((await mount.inspect()).messages.map(message => message.type)).toEqual(['shell.ready', 'identity.getPublicKey']);
});

test('a timed-out request rejects and its late reply cannot resolve a later call', async ({ host, page }) => {
  await page.clock.install();
  await page.addInitScript(() => {
    if (window !== window.top) Object.defineProperty(window.crypto, 'randomUUID', { value: undefined });
  });
  const mount = await host.open({ domains: ['theme'], manual: true });
  const frame = await mount.frame();
  await frame.evaluate(() => {
    window.first = window.napplet.theme.get().catch(error => error.message);
  });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(1);
  await page.clock.fastForward(30_001);
  expect(await frame.evaluate(() => window.first)).toMatch(/theme\.get timed out/);
  await frame.evaluate(() => { window.next = window.napplet.theme.get(); });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(2);
  const [first, next] = (await mount.inspect()).messages;
  expect(first.id).toMatch(/^napplet-/);
  expect(first.id).not.toBe(next.id);
  const colors = { background: '#ffffff', text: '#333333', primary: '#0066cc' };
  await mount.send({ type: 'theme.get.result', id: first.id, theme: { name: 'Old', colors } });
  await mount.send({ type: 'theme.get.result', id: next.id, theme: { name: 'New', colors } });
  expect(await frame.evaluate(() => window.next)).toEqual({ name: 'New', colors });
});
