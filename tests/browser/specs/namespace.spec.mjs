import { readFileSync } from 'node:fs';
import { expect, signedDocument, test } from '../lib/host.mjs';

// Captured from the pinned kehto/web build by the shell parity tooling.
const vectors = new URL('../../../crates/shell/tests/projection-vectors.json', import.meta.url);
const { bindings } = JSON.parse(readFileSync(vectors, 'utf8'));
const domains = Object.keys(bindings);

test('all web domains have the same names, nested operations and arities in a verified frame', async ({ host }) => {
  const signed = signedDocument({ required: domains, optional: [] });
  const mount = await host.open({ domains, signed });
  const frame = await mount.frame();
  const actual = await frame.evaluate(async () => {
    const { capabilities } = await window.napplet.shell.ready();
    function shape(value) {
      if (typeof value === 'function') return value.length;
      if (Array.isArray(value)) return 'array';
      if (value === null || typeof value !== 'object') return typeof value;
      return Object.fromEntries(Object.entries(value).map(([name, item]) => [name, shape(item)]));
    }
    return { bindings: shape(window.napplet), domains: [...capabilities.domains].sort() };
  });
  expect(actual).toEqual({ bindings, domains: [...domains].sort() });
  const trace = await mount.inspect();
  expect(trace.hellos).toBe(1);
  expect(trace.messages.map(message => message.type).sort()).toEqual(['gamepad.subscribe', 'shell.ready']);
});

test('one verified account reads the same data across identity, relay, outbox, lists and DM', async ({ host }) => {
  const mount = await host.open({
    domains: ['identity', 'common', 'relay', 'count', 'lists', 'outbox', 'dm', 'link', 'cvm', 'intent'],
  });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { identity, common, relay, count, lists, outbox, dm, link, cvm, intent } = window.napplet;
    const pubkey = await identity.getPublicKey();
    const encoded = await common.encodeNip19({ type: 'npub', hex: pubkey });
    const [decoded, invalid, status, conversations, folders, profile, relays, follows] = await Promise.all([
      common.decodeNip19(encoded.value), common.decodeNip19('invalid'), dm.status(), dm.conversations({}),
      lists.supported(), identity.getProfile(), identity.getRelays(), identity.getFollows(),
    ]);
    const filter = { kinds: [1], limit: 3 };
    const [notes, view, total, refused, opened, denied, registry, has, options] = await Promise.all([
      relay.query(filter), outbox.query(filter), count.query({ kinds: [1] }), count.query([]),
      link.open('https://example.test/'), link.open('file:///example'),
      cvm.registry.list(), cvm.registry.has({ family: 'echo' }), intent.available('profile'),
    ]);
    return {
      pubkey, encoded, decoded, invalid, status, conversations: conversations.conversations.length,
      profile, relays, follows, lists: folders.lists.map(list => list.type),
      ids: notes.map(row => row.event.id), outboxIds: view.events.map(row => row.event.id),
      total, refused, opened, denied, has, families: registry.map(row => row.family), options,
    };
  });
  expect(result.pubkey).toMatch(/^[a-f0-9]{64}$/);
  expect(result.encoded).toMatchObject({ ok: true, nip19Type: 'npub', value: expect.stringMatching(/^npub1/) });
  expect(result.decoded).toMatchObject({ ok: true, hex: result.pubkey });
  expect(result.invalid).toMatchObject({ ok: false, error: 'invalid-nip19' });
  expect(result.status).toMatchObject({ available: true, ownerPubkey: result.pubkey });
  expect(result.conversations).toBeGreaterThan(0);
  expect(result.profile).toBeTruthy();
  expect(Object.keys(result.relays).length).toBeGreaterThan(0);
  expect(result.follows.length).toBeGreaterThan(0);
  expect(result.lists).toContain('mute-list');
  expect(result.ids).toHaveLength(3);
  expect(result.outboxIds).toEqual(result.ids);
  expect(result.total).toMatchObject({ ok: true, count: expect.any(Number) });
  expect(result.total.count).toBeGreaterThanOrEqual(result.ids.length);
  expect(result.refused).toMatchObject({ ok: false, error: 'invalid-filter' });
  expect(result.opened.status).toBe('opened');
  expect(result.denied).toMatchObject({ status: 'denied', error: 'unsupported-scheme' });
  expect(result.families).toContain('echo');
  expect(result.has).toBe(true);
  expect(result.options).toMatchObject({ available: true, archetype: 'profile' });
});

test('caller fields cannot override operation names or binding-generated request IDs', async ({ host }) => {
  const mount = await host.open({ domains: ['config', 'notify', 'dm'] });
  const frame = await mount.frame();
  const values = await frame.evaluate(async () => {
    const { config, notify, dm } = window.napplet;
    const schema = {
      $schema: 'http://json-schema.org/draft-07/schema#',
      type: 'object', properties: { theme: { type: 'string', default: 'dark' } },
    };
    await config.registerSchema(schema, 1);
    const settings = await config.get();
    const type = 'storage.keys';
    config.openSettings({ type, section: 'theme' });
    notify.registerChannel({ type, channelId: 'updates', label: 'Updates' });
    const permission = await notify.requestPermission('updates');
    const id = 'caller-chosen';
    const { notificationId } = await notify.send({ type, id, title: 'Update', channel: 'updates' });
    const page = await dm.conversations({ type, id });
    return { settings, registered: config.schema === schema, permission, notificationId, count: page.conversations.length };
  });
  expect(values).toMatchObject({
    settings: { theme: 'dark' }, registered: true, permission: { granted: true }, notificationId: expect.any(String),
  });
  expect(values.count).toBeGreaterThan(0);
  const { messages } = await mount.inspect();
  expect(messages.map(({ type }) => type)).toEqual([
    'config.registerSchema', 'config.get', 'config.openSettings', 'notify.channel.register',
    'notify.permission.request', 'notify.send', 'dm.conversations',
  ]);
  const ids = messages.filter(message => 'id' in message).map(message => message.id);
  expect(new Set(ids).size).toBe(5);
  expect(ids).not.toContain('caller-chosen');
});

test('canonical intent delivery takes priority and legacy fallback warns once without the payload', async ({ host, page }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.text().includes('KEHTO_COMPAT_INTENT_INC')) warnings.push(message.text());
  });
  const mount = await host.open({ domains: ['inc', 'intent'], manual: true });
  const frame = await mount.frame();
  const delivery = {
    sender: 'writer', archetype: 'feed', action: 'open', convention: 'napplet:feed/open',
    payload: { category: 'private' },
  };
  await frame.evaluate(convention => {
    window.received = [];
    const { inc, intent } = window.napplet;
    window.legacy = inc.on(convention, event => window.received.push(['legacy', event]));
    window.canonical = intent.onDelivery(event => window.received.push(['canonical', event]));
  }, delivery.convention);
  await mount.bound();
  const send = () => mount.send({ type: 'intent.deliver', delivery });
  await send();
  await frame.waitForFunction(() => window.received.length === 1);
  expect(warnings).toEqual([]);
  await frame.evaluate(() => window.canonical.close());
  await send();
  await send();
  await frame.waitForFunction(() => window.received.length === 3);
  const received = await frame.evaluate(() => {
    window.legacy.close();
    return window.received;
  });
  expect(received[0]).toEqual(['canonical', delivery]);
  expect(received.slice(1).map(([name]) => name)).toEqual(['legacy', 'legacy']);
  expect(warnings).toHaveLength(1);
  expect(warnings[0]).toMatch(/window\.napplet\.intent\.onDelivery.*once per iframe/);
  expect(warnings[0]).not.toContain('private');
});

test('an unsupported name grants no operation, port or native registration', async ({ host, page }) => {
  const unknown = 'unrecognized';
  const signed = signedDocument({ required: [unknown], optional: [] });
  await expect(host.prepare({ signed, domains: [unknown] })).rejects.toThrow(/required domains unavailable/);
  await expect(page.locator('iframe')).toHaveCount(0);

  // The verifier prevents this unsupported name from reaching the renderer.
  // Exercise the standalone upstream fallback in an unregistered fault frame.
  const path = new URL('../../../crates/shell/src/projection/vendor/prelude.html', import.meta.url);
  const template = readFileSync(path, 'utf8');
  const prelude = template.replace('["__KEHTO_DOMAINS__"]', JSON.stringify([unknown]));
  const marker = 'unregistered binding ';
  const report = page.waitForEvent('console', message => message.text().startsWith(marker));
  const attempt = await host.fault(prelude + `<script>
    console.info('unregistered binding ' + JSON.stringify({
      names: Object.keys(window.napplet),
      properties: Reflect.ownKeys(window.napplet.unrecognized),
      port: Object.values(Object.getOwnPropertyDescriptors(window)).some(item => item.value instanceof MessagePort),
      driver: typeof window.harness
    }));
  </script>`);
  expect(JSON.parse((await report).text().slice(marker.length))).toEqual({
    names: [unknown], properties: [], port: false, driver: 'undefined',
  });
  await expect(attempt.element).toHaveCount(0);
  expect(await attempt.inspect()).toMatchObject({
    hellos: 1, accepted: false, messages: [], closed: ['host-error'],
    windowMessages: [{ data: { type: 'napplet.hello' }, ports: 1, closed: 1 }],
  });
  await expect(host.command({ op: 'hello', slot: 0 })).rejects.toThrow(/unknown slot/);
});
