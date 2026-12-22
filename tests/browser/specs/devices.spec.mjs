import { expect, test } from '../lib/host.mjs';

test('mock serial and BLE expose scoped handles and reject writes after close', async ({ host }) => {
  const mount = await host.open({ domains: ['serial', 'ble'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { serial, ble } = window.napplet;
    const events = [];
    const serialHandler = serial.onEvent(event => events.push(event));
    const { session: port } = await serial.open({ filters: [{ usbVendorId: 9025 }], options: { baudRate: 115200 } });
    await serial.write(port.id, Uint8Array.of(0, 1, 200, 255));
    await serial.close(port.id, 'finished');
    const serialError = await serial.write(port.id, [1]).catch(error => error.message);
    serialHandler.close();

    const bleEvents = [];
    const bleListener = ble.onEvent(event => bleEvents.push(event));
    const { session: tag } = await ble.open({ acceptAllDevices: true });
    const target = { service: 'battery_service', characteristic: 'battery_level' };
    const services = await ble.services(tag.id);
    const battery = await ble.read(tag.id, target);
    const writable = services.find(service => service.characteristics.some(item => item.properties.write));
    const characteristic = writable.characteristics.find(item => item.properties.write);
    await ble.write(tag.id, { service: writable.uuid, characteristic: characteristic.uuid }, [1, 2]);
    await ble.subscribe(tag.id, target);
    await ble.unsubscribe(tag.id, target);
    await ble.close(tag.id, 'finished');
    const bleError = await ble.write(tag.id, target, [1]).catch(error => error.message);
    bleListener.close();
    return { port, events, serialError, tag, services, battery, bleError, bleEvents };
  });
  expect(result.port).toMatchObject({ state: 'open', info: { usbVendorId: 9025 } });
  expect(result.events).toContainEqual({ type: 'data', sessionId: result.port.id, data: [0, 1, 200, 255] });
  expect(result.tag).toMatchObject({ state: 'open', device: { name: 'Kehto Sensor Tag' } });
  expect(result.services[0].characteristics[0]).toMatchObject({ properties: { read: true, notify: true } });
  expect(result.battery).toEqual([87]);
  expect(result.serialError).toBe('session not found');
  expect(result.bleError).toBe('session not found');
  expect(result.bleEvents).toContainEqual(expect.objectContaining({ sessionId: result.tag.id, type: 'closed' }));
});

test('two mock WebRTC endpoints exchange JSON and canonical bytes through the private port', async ({ host }) => {
  const join = async () => {
    const mount = await host.open({ domains: ['webrtc'] });
    const frame = await mount.frame();
    const session = await frame.evaluate(async () => {
      const { webrtc } = window.napplet;
      window.events = [];
      window.listener = webrtc.onEvent(event => window.events.push(event));
      const { session } = await webrtc.open({ scope: { type: 'room', room: 'demo' } });
      window.session = session;
      return session;
    });
    return { mount, frame, session };
  };
  const writer = await join();
  expect(writer.session).toMatchObject({ ordered: true, state: 'connecting' });
  const reader = await join();
  await writer.frame.evaluate(async () => {
    const { webrtc } = window.napplet;
    await webrtc.send(window.session.id, { count: 7 });
    await webrtc.sendBytes(window.session.id, 'AAEC/w==');
  });
  await expect.poll(async () => (await reader.mount.inspect()).replies.map(reply => reply.event?.type))
    .toContain('bytes');
  await reader.frame.waitForFunction(() => window.events.some(event => event.type === 'bytes'));
  const events = await reader.frame.evaluate(() => window.events.filter(event => ['message', 'bytes'].includes(event.type)));
  expect(events).toMatchObject([
    { type: 'message', sessionId: reader.session.id, payload: { count: 7 } },
    { type: 'bytes', sessionId: reader.session.id, bytes: 'AAEC/w==' },
  ]);
  const error = await writer.frame.evaluate(async () => {
    const { webrtc } = window.napplet;
    await webrtc.close(window.session.id, 'done');
    window.listener.close();
    return webrtc.send(window.session.id, 'late').catch(error => error.message);
  });
  expect(error).toBe('session not found');
});

test('gamepad snapshots respect focus and do not share mutable values with subscribers', async ({ host }) => {
  const mount = await host.open({ domains: ['gamepad'] });
  const frame = await mount.frame();
  await frame.waitForFunction(() => window.napplet.gamepad.focused);
  const original = await frame.evaluate(() => {
    const { gamepad } = window.napplet;
    window.states = [];
    window.first = gamepad.onChange(state => {
      if (state.pads[0]) state.pads[0].axes[0] = 9;
    });
    window.second = gamepad.onChange(state => window.states.push(state));
    return gamepad.getGamepads()[0];
  });
  const moving = { ...original, timestamp: 5, axes: [0.5] };
  const send = (focused, pads, extra) => mount.send({ type: 'gamepad.state', available: true, focused, pads, ...extra });
  await send(false, [moving]);
  await send(true, [{ ...moving, axes: [7] }]);
  await send(true, [moving], { id: 'unsolicited' });
  await send(true, [moving, null]);
  await frame.waitForFunction(() => window.states.length === 1);
  const state = await frame.evaluate(() => {
    const snapshot = window.napplet.gamepad.getGamepads();
    snapshot[0].axes[0] = -1;
    return [window.states[0].pads, window.napplet.gamepad.getGamepads()];
  });
  expect(state).toEqual([[moving, null], [moving, null]]);
  await send(false, [], { available: false, reason: 'blocked' });
  await frame.waitForFunction(() => !window.napplet.gamepad.available);
  expect(await frame.evaluate(() => {
    window.first.close();
    window.second.close();
    return window.states;
  })).toEqual([
    { available: true, focused: true, pads: [moving, null] },
    { available: false, focused: false, reason: 'blocked', pads: [] },
  ]);
});

test('bound shortcuts stay local while input, composition and bare modifiers stay private', async ({ host }) => {
  const mount = await host.open({ domains: ['keys'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async () => {
    const { keys } = window.napplet;
    const action = { id: 'editor.save', label: 'Save', defaultKey: 'Ctrl+S' };
    const binding = await keys.registerAction(action);
    const duplicate = await keys.registerAction(action).catch(error => error.message);
    let saves = 0;
    const subscribed = keys.onAction(action.id, () => { saves++; });
    function press(target, key, options) {
      return target.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key, ...options }));
    }
    const input = document.body.appendChild(document.createElement('input'));
    const control = { ctrlKey: true, code: 'KeyS' };
    const inputAllowed = press(input, 's', control);
    press(document.body, 'Shift');
    press(document.body, 'x', { isComposing: true });
    const shortcutAllowed = press(document.body, 's', control);
    press(document.body, 'Escape', { code: 'Escape' });
    subscribed.close();
    keys.unregisterAction(action.id);
    press(document.body, 's', control);
    return { binding, duplicate, saves, inputAllowed, shortcutAllowed };
  });
  expect(result).toMatchObject({
    binding: { actionId: 'editor.save', binding: 'Ctrl+S' },
    duplicate: 'duplicate action ID', saves: 1, inputAllowed: true, shortcutAllowed: false,
  });
  await expect.poll(async () => (await mount.inspect()).messages.filter(message => message.type === 'keys.forward'))
    .toEqual([
      { type: 'keys.forward', key: 'Escape', code: 'Escape', ctrl: false, alt: false, shift: false, meta: false },
      { type: 'keys.forward', key: 's', code: 'KeyS', ctrl: true, alt: false, shift: false, meta: false },
    ]);
});
