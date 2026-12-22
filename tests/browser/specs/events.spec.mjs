import { v2 as nip44 } from 'nostr-tools/nip44';
import { finalizeEvent, generateSecretKey, getPublicKey } from 'nostr-tools/pure';
import { expect, test } from '../lib/host.mjs';

test('shell playback retains current state and terminal events for late observers', async ({ host, page }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.text().includes('KEHTO-MEDIA-')) warnings.push(message.text());
  });
  const mount = await host.open({ domains: ['media', 'theme'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { media, theme } = window.napplet;
    const { sessionId } = await media.createSession({
      owner: 'shell', source: { url: 'https://example.test/clip.mp3', mimeType: 'audio/mpeg' }, autoplay: true,
    });
    // The theme round trip ensures initial controls, capabilities and state
    // have arrived before we add any observers.
    await theme.get();
    const controls = [], actions = [], states = [], terminal = [];
    const handlers = [
      media.onControls(sessionId, value => controls.push(value)),
      media.onCapabilities(sessionId, value => actions.push(value)),
      media.onState(sessionId, value => states.push(value)),
      media.onEnded(sessionId, value => terminal.push(value)),
    ];
    media.command(sessionId, { action: 'pause' });
    media.sendCommand(sessionId, 'seek', 8);
    media.sendCommand(sessionId, 'seek', 10);
    media.destroySession(sessionId);
    await theme.get();
    handlers.forEach(handle => handle.close());
    media.onEnded(sessionId, value => terminal.push(value)).close();
    media.command(sessionId, { action: 'play' });
    await theme.get();
    return { sessionId, controls, actions, states, terminal };
  });
  expect(result.actions[0]).toContain('pause');
  expect(result.controls[0]).toContain('seek');
  expect(result.states[0]).toMatchObject({ status: 'playing', position: 0 });
  expect(result.states.at(-1)).toMatchObject({ status: 'paused', position: 10 });
  expect(result.terminal).toEqual(Array(2).fill({ sessionId: result.sessionId, reason: 'destroyed' }));
  const commands = (await mount.inspect()).messages.filter(message => message.type === 'media.command');
  expect(commands.map(({ action }) => action)).toEqual(['pause', 'seek', 'seek']);
  expect(warnings).toEqual([expect.stringMatching(/SEND-COMMAND.*media\.command.*once per endpoint/)]);
});

test('applet-owned playback handles commands through the matching session only', async ({ host }) => {
  const mount = await host.open({ domains: ['media'] });
  const frame = await mount.frame();
  const sessionId = await frame.evaluate(async () => {
    const { media } = window.napplet;
    const { sessionId } = await media.createSession({ owner: 'napplet', metadata: { title: 'Track' } });
    media.updateSession(sessionId, { title: 'Updated' });
    media.reportCapabilities(sessionId, ['pause', 'seek']);
    media.reportState(sessionId, { status: 'playing', position: 42, duration: 180 });
    window.commands = [];
    window.listener = media.onCommand(sessionId, command => window.commands.push(command));
    return sessionId;
  });
  await mount.send({ type: 'media.command', sessionId: 'stale', action: 'stop' });
  await mount.send({ type: 'media.command', sessionId, action: 'seek', value: 15 });
  await frame.waitForFunction(() => window.commands.length);
  expect(await frame.evaluate(id => {
    window.listener.close();
    window.napplet.media.destroySession(id);
    return window.commands;
  }, sessionId)).toEqual([{ action: 'seek', value: 15 }]);
  await expect.poll(async () => (await mount.inspect()).replies.at(-1))
    .toMatchObject({ type: 'media.session.ended', sessionId, reason: 'destroyed' });
});

test('configuration and notification subscriptions receive typed updates and unsubscribe', async ({ host }) => {
  const mount = await host.open({ domains: ['notify', 'config'] });
  const frame = await mount.frame();
  const notice = await frame.evaluate(async () => {
    const { config, notify } = window.napplet;
    const invalid = { type: 'object', properties: { user: { type: 'string', pattern: '^[a-z]+$' } } };
    const error = await config.registerSchema(invalid).catch(error => error.message);
    await config.registerSchema({ type: 'object', properties: { theme: { type: 'string', default: 'dark' } } });
    const events = window.events = {};
    window.off = config.onSchemaError(({ code }) => { events.code = code; });
    window.listeners = [
      config.subscribe(values => { events.theme = values.theme; }),
      notify.onControls(items => { events.controls = items; }),
      notify.onAction((id, action) => { events.action = [id, action]; }),
      notify.onClicked(id => { events.click = id; }),
      notify.onDismissed((id, reason) => { events.dismissed = [id, reason]; }),
    ];
    const { notificationId } = await notify.send({
      title: 'Update', actions: [{ id: 'read', label: 'Read' }],
    });
    notify.badge(1);
    return { notificationId, error };
  });
  expect(notice.error).toContain('pattern');
  const { notificationId } = notice;
  await frame.waitForFunction(() => window.events.theme === 'dark');
  await mount.send({ type: 'config.values', values: { theme: 'light' } });
  await mount.send({ type: 'config.schemaError', code: 'no-schema', error: 'schema no longer present' });
  await mount.send({ type: 'notify.action', notificationId, actionId: 'read' });
  await mount.send({ type: 'notify.clicked', notificationId });
  await mount.send({ type: 'notify.dismissed', notificationId, reason: 'user' });
  await frame.waitForFunction(() => window.events.dismissed);
  expect(await frame.evaluate(id => {
    window.off();
    window.listeners.forEach(listener => listener.close());
    window.napplet.notify.dismiss(id);
    return window.events;
  }, notificationId)).toEqual({
    theme: 'light', code: 'no-schema', controls: expect.arrayContaining(['actions']),
    action: [notificationId, 'read'], click: notificationId, dismissed: [notificationId, 'user'],
  });
  await expect.poll(async () => (await mount.inspect()).messages.slice(-2)).toEqual([
    { type: 'config.unsubscribe' }, { type: 'notify.dismiss', notificationId },
  ]);
});

test('relay and outbox subscriptions correlate events and preserve explicit relay hints', async ({ host }) => {
  const mount = await host.open({ domains: ['relay', 'outbox', 'theme'] });
  const frame = await mount.frame();
  const relayHint = 'wss://relay-a.example.org';
  const result = await frame.evaluate(async relayHint => {
    const { relay, outbox, theme } = window.napplet;
    const filters = { kinds: [1], limit: 1 };
    const relayIds = [], outboxIds = [], closed = [];
    let complete = 0;
    const primary = relay.subscribe(filters, result => relayIds.push(result.event.id), () => complete++);
    const hinted = relay.subscribe(filters, () => {}, () => complete++, { relay: relayHint });
    const feed = outbox.subscribe([filters]);
    const events = feed.on('event', result => outboxIds.push(result.event.id));
    const terminal = feed.on('closed', reason => closed.push(reason));
    await theme.get();
    primary.close();
    primary.close();
    hinted.close();
    events.close();
    window.tracked = { feed, terminal, closed };
    return { relayIds, outboxIds, complete };
  }, relayHint);
  expect(result.relayIds).toHaveLength(1);
  expect(result.outboxIds).toEqual(result.relayIds);
  expect(result.complete).toBe(2);
  const subscriptions = (await mount.inspect()).messages.filter(message => message.type.endsWith('.subscribe'));
  expect(subscriptions[1]).toMatchObject({ type: 'relay.subscribe', relay: relayHint });
  const subId = subscriptions[2].subId;
  await mount.send({ type: 'outbox.closed', subId, reason: 'finished' });
  await frame.waitForFunction(() => window.tracked.closed.length);
  expect(await frame.evaluate(() => {
    const { feed, terminal, closed } = window.tracked;
    terminal.close();
    feed.close();
    return closed;
  })).toEqual(['finished']);
  await expect.poll(async () => (await mount.inspect()).messages.filter(message => message.type.endsWith('.close'))
    .map(message => message.subId)).toEqual(subscriptions.map(message => message.subId));
});

test('publish replies stay correlated when returned out of order and closed subscriptions stay closed', async ({ host }) => {
  const mount = await host.open({ domains: ['relay', 'notify', 'resource'], manual: true });
  const frame = await mount.frame();
  const signer = generateSecretKey();
  const recipient = getPublicKey(generateSecretKey());
  const note = { kind: 1, tags: [], created_at: 1767225600, content: 'public' };
  const privateNote = { ...note, kind: 14, tags: [['p', recipient]], content: 'test message' };
  await frame.evaluate(({ note, privateNote, recipient }) => {
    const { relay, notify, resource } = window.napplet;
    window.events = [];
    relay.subscribe({ kinds: [1] }, event => window.events.push(event), () => window.events.push('eose'));
    window.results = Promise.all([
      relay.publish(note), relay.publishEncrypted(privateNote, recipient),
      notify.send({ title: 'Update' }).catch(error => error.message),
    ]);
    resource.hydrateResourceCache();
  }, { note, privateNote, recipient });
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(4);
  const [sub, plain, sealed, notify] = (await mount.inspect()).messages;
  expect(plain).toEqual({ type: 'relay.publish', id: expect.any(String), event: note });
  expect(sealed).toEqual({
    type: 'relay.publishEncrypted', id: expect.any(String), event: privateNote, encryption: 'nip44', recipient,
  });
  // Structured clone removes the signer's local verification marker.
  const signed = structuredClone(finalizeEvent(note, signer));
  const key = nip44.utils.getConversationKey(signer, recipient);
  const encrypted = structuredClone(finalizeEvent({ ...privateNote, content: nip44.encrypt(privateNote.content, key) }, signer));
  await mount.send({ type: 'relay.closed', subId: sub.subId, reason: 'finished' });
  await mount.send({ type: 'relay.event', subId: sub.subId, result: { event: signed } });
  await mount.send({ type: 'relay.publishEncrypted.result', id: sealed.id, ok: true, event: encrypted });
  await mount.send({ type: 'relay.publish.result', id: plain.id, ok: true, event: signed });
  await mount.send({ type: 'notify.send.result', id: notify.id });
  expect(await frame.evaluate(() => window.results)).toEqual([
    signed, encrypted, 'notify.send.result missing notificationId',
  ]);
  expect(await frame.evaluate(() => window.events)).toEqual([]);
});

test('host changes reach the exact identity, intent, key and ContextVM subscriptions', async ({ host }) => {
  const mount = await host.open({ domains: ['keys', 'identity', 'cvm', 'intent'] });
  const frame = await mount.frame();
  const server = await frame.evaluate(async () => {
    const { keys, identity, cvm, intent } = window.napplet;
    const [{ pubkey }] = await cvm.discover();
    await cvm.listTools({ pubkey });
    await keys.registerAction({ id: 'editor.open', label: 'Open' });
    window.events = [];
    window.subscriptions = [
      identity.onChanged(key => window.events.push(['identity', key])),
      cvm.onEvent((server, message) => window.events.push(['cvm', server, message])),
      intent.onChanged(availability => window.events.push(['intent', availability])),
      keys.onAction('editor.open', () => window.events.push(['keys'])),
    ];
    return { pubkey };
  });
  const pubkey = getPublicKey(generateSecretKey());
  const message = { jsonrpc: '2.0', method: 'notifications/tools/list_changed' };
  const availability = { archetype: 'profile', available: false, candidates: [] };
  await mount.send({ type: 'identity.changed', pubkey });
  await mount.send({ type: 'cvm.event', server, message });
  await mount.send({ type: 'intent.changed', availability });
  await mount.send({ type: 'keys.bindings', bindings: [
    { actionId: 'invalid', key: 'Unexpected+X' },
    { actionId: 'editor.open', key: 'Alt+Shift+Meta+O' },
  ] });
  await mount.send({ type: 'keys.action', actionId: 'editor.open' });
  await frame.waitForFunction(() => window.events.length === 4);
  const events = await frame.evaluate(() => {
    document.dispatchEvent(new KeyboardEvent('keydown', {
      key: 'o', altKey: true, shiftKey: true, metaKey: true,
    }));
    // Application components sometimes shadow standard DOM methods. A
    // throwing closest() must not break keyboard delivery for this element.
    const element = document.body.appendChild(document.createElement('button'));
    element.closest = () => { throw new Error('component method'); };
    element.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Escape' }));
    window.subscriptions.forEach(subscription => subscription.close());
    return window.events;
  });
  expect(events).toEqual([
    ['identity', pubkey], ['cvm', server, message], ['intent', availability], ['keys'], ['keys'],
  ]);
  await expect.poll(async () => (await mount.inspect()).messages.at(-1))
    .toMatchObject({ type: 'keys.forward', key: 'Escape' });
});
