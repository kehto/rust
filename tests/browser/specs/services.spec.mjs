import { expect, test } from '../lib/host.mjs';

test('mock DM history and live messages agree on the sender and subscription identity', async ({ host }) => {
  const frame = await (await host.open({ domains: ['dm', 'identity'] })).frame();
  const result = await frame.evaluate(async () => {
    const { dm, identity } = window.napplet;
    const user = await identity.getPublicKey();
    const [group] = (await dm.conversations({ limit: 1 })).conversations;
    const conversationId = group.id;
    const recipients = group.participants.map(peer => peer.pubkey).filter(key => key !== user);
    const history = await dm.messages({ conversationId, limit: 1 });
    const events = [];
    const listener = dm.onMessage((message, id) => events.push({ message, id }));
    const { subscriptionId } = await dm.subscribe({ conversationId });
    const sent = await dm.send({ conversationId, recipients, content: 'check' });
    const closed = await dm.unsubscribe(subscriptionId);
    await dm.send({ conversationId, recipients, content: 'after close' });
    const absent = await dm.messages({ conversationId: 'absent' });
    listener.close();
    return { user, history, events, subscriptionId, sent, closed, absent };
  });
  expect(result.sent).toMatchObject({
    ok: true, message: { content: 'check', senderPubkey: result.user, status: 'sent' },
  });
  expect(result.history.messages[0].conversationId).toBe(result.sent.message.conversationId);
  expect(result.events).toEqual([{ id: result.subscriptionId, message: result.sent.message }]);
  expect(result.closed).toEqual({ ok: true });
  expect(result.absent.error).toBe('not found');
});

test('common actions and list updates stay in the shared mock event store', async ({ host }) => {
  const frame = await (await host.open({ domains: ['identity', 'common', 'lists', 'outbox', 'relay'] })).frame();
  const result = await frame.evaluate(async () => {
    const { identity, common, lists, outbox, relay } = window.napplet;
    const pubkey = await identity.getPublicKey();
    const [bookmarks, badges, zaps, muted, blocked, profile, follows] = await Promise.all([
      identity.getList('bookmarks'), identity.getBadges(), identity.getZaps(), identity.getMutes(),
      identity.getBlocked(), common.getProfile(pubkey), common.follows(),
    ]);
    const list = { kind: 10000 };
    const items = [{ itemType: 'hashtag', value: 'browser' }];
    const added = await lists.add(list, items);
    const removed = await lists.remove(list, items);
    const note = { kind: 1, content: 'A mock note', created_at: 1767225600, tags: [] };
    const published = await outbox.publish(note);
    const stored = await outbox.getEvent(published.event.id);
    const plan = await outbox.resolveRelays({ authors: [pubkey] });
    const action = await common.react(published.event.id, '+');
    const report = await common.report({ type: 'pubkey', pubkey: follows.pubkeys[0] }, 'spam', 'mock only');
    const failures = await Promise.all([common.follow('invalid'), common.unfollow('invalid')]);
    const unsigned = await relay.publish(note).catch(error => error.message);
    return {
      lists: [bookmarks, badges, zaps, muted, blocked].map(records => Array.isArray(records)),
      pubkey, profile, added, removed, published, stored, plan, action, report, failures, unsigned,
    };
  });
  expect(result.lists).toEqual(Array(5).fill(true));
  expect(result.profile).toMatchObject({ ok: true, pubkey: result.pubkey });
  expect(result.added).toMatchObject({ ok: true, added: 1, event: { kind: 10000 } });
  expect(result.removed).toMatchObject({ ok: true, removed: 1, event: { kind: 10000 } });
  expect(result.published.event.pubkey).toBe(result.pubkey);
  expect(result.stored.result.event).toEqual(result.published.event);
  expect(result.plan.relays.length).toBeGreaterThan(0);
  expect(result.action).toMatchObject({ ok: true, event: { kind: 7, content: '+' } });
  expect(result.report).toMatchObject({ ok: true, event: { kind: 1984, content: 'mock only' } });
  expect(result.failures).toEqual(Array(2).fill({ ok: false, error: 'invalid-pubkey' }));
  expect(result.unsigned).toBe('no signer configured');
});

test('ContextVM registry and discovery agree, surface MCP errors and isolate legacy calls', async ({ host, page }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.text().includes('KEHTO_CVM_FAMILY_SELECTOR')) warnings.push(message.text());
  });
  const mount = await host.open({ domains: ['cvm'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { cvm } = window.napplet;
    const servers = await cvm.discover();
    const ref = ({ pubkey, relays }) => ({ pubkey, relays });
    const echo = ref(servers.find(server => server.name === 'EchoVM'));
    const catalog = ref(servers.find(server => server.capabilities.includes('resources')));
    const selector = { family: 'echo' };
    const descriptor = await cvm.registry.describe(selector);
    const direct = await cvm.registry.call(selector, 'echo', { text: 'ping' });
    const tools = await cvm.listTools(echo);
    const viaServer = await cvm.callTool(echo, 'echo', { text: 'ping' });
    const absent = await cvm.listResources(echo).catch(error => error.message);
    const [entry] = await cvm.listResources(catalog);
    const content = await cvm.readResource(catalog, entry.uri);
    await cvm.close(catalog);
    await cvm.close(echo);
    return { descriptor, echo, direct, viaServer, tools, absent, entry, content };
  });
  expect(result.descriptor.providers).toContainEqual(result.echo);
  expect(result.tools).toContainEqual(expect.objectContaining({ name: 'echo' }));
  expect(result.direct).toMatchObject({ isError: false, content: [{ type: 'text', text: 'ping' }] });
  expect(result.viaServer).toEqual(result.direct);
  expect(result.absent).toContain('resources/list: Method not found');
  expect(result.content).toMatchObject({ uri: result.entry.uri, mimeType: result.entry.mimeType });
  expect(warnings).toEqual([]);
  expect(await frame.evaluate(async () => [
    await window.napplet.cvm.registry.has('echo', { timeoutMs: 2000 }),
    await window.napplet.cvm.registry.has('echo'),
  ])).toEqual([true, true]);
  expect((await mount.inspect()).messages.slice(-2).map(message => message.selector))
    .toEqual(Array(2).fill({ family: 'echo' }));
  expect(warnings).toEqual([expect.stringMatching(/\{ family \}.*\{ schemaHash \}.*once per iframe/)]);
  expect(warnings[0]).not.toContain('echo');
});
