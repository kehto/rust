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
