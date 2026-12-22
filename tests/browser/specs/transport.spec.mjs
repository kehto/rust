import { expect, probe, signedDocument, test } from '../lib/host.mjs';

async function retired(mount, ...reasons) {
  await expect(mount.element).toHaveCount(0);
  await expect.poll(mount.inspect).toMatchObject({ closed: [expect.any(String)] });
  const state = await mount.inspect();
  expect(reasons).toContain(state.closed[0]);
  for (const event of state.windowMessages) expect(event.closed).toBe(event.ports);
  if (mount.slot >= 0) await expect.poll(mount.inspect).toMatchObject({ retired: true });
  expect(await mount.send({ type: 'shell.init', capabilities: { domains: [] }, services: [] })).toBe(false);
}

for (const [type, ports, reason] of [
  ['napplet.hello', 0, 'invalid-hello'],
  ['napplet.hello', 2, 'invalid-hello'],
  ['shell.ready', 1, 'window-message'],
]) {
  test('bootstrap fault closes every transferred port for ' + type + ' with ' + ports + ' ports', async ({ host }) => {
    // Fault cases intentionally omit the trusted bootstrap. They exercise only
    // the parent's admission boundary and never get a Rust registration.
    const script = [
      'const ports = Array.from({length:' + ports + '}, () => new MessageChannel().port2);',
      'parent.postMessage({type:' + JSON.stringify(type) + '}, "*", ports);',
    ].join('\n');
    const invalid = await host.fault('<script>' + script + '</script>');
    await retired(invalid, reason);
    const trace = await invalid.inspect();
    expect(trace.hellos).toBe(0);
    expect(trace.windowMessages[0]).toEqual({ data: { type }, ports, closed: ports });
  });
}

test('a queued valid hello cannot recover a rejected handoff', async ({ host, page }) => {
  const invalid = await host.fault(`<script>
    parent.postMessage({type:"napplet.hello"}, "*");
    parent.postMessage({type:"napplet.hello"}, "*", [new MessageChannel().port2]);
  </script>`);
  await expect(invalid.element).toHaveCount(0);
  // A retry can arrive after the listener has been removed. The retired
  // document is then an unknown source. It must never enter onHello.
  await page.evaluate(() => new Promise(resolve => {
    window.addEventListener('message', () => resolve(), { once: true });
    window.postMessage('queue-drained', '*');
  }));
  expect(await invalid.inspect()).toMatchObject({ closed: ['invalid-hello'], hellos: 0 });
});

async function observeDrops(page) {
  await page.evaluate(() => {
    const logs = window.drops = { reported: [], thrown: 0, rejected: 0 };
    const { observers } = window.harness;
    observers.set('record', info => logs.reported.push(info));
    observers.set('throw', () => {
      logs.thrown++;
      throw new Error('Observer failed');
    });
    observers.set('reject', async () => {
      logs.rejected++;
      throw new Error('Async observer failed');
    });
  });
  return () => page.evaluate(() => window.drops);
}

test('an unrelated window cannot hand off a port or cause a legitimate frame to close', async ({ host, page }) => {
  const drops = await observeDrops(page);
  const mount = await host.open({ observer: 'record' });
  const frame = await mount.frame();
  await mount.bound();
  await page.evaluate(() => new Promise(resolve => {
    const unrelated = document.createElement('iframe');
    unrelated.sandbox = 'allow-scripts';
    unrelated.srcdoc = '<script>parent.postMessage({type:"napplet.hello"}, "*", [new MessageChannel().port2])</script>';
    function received(event) {
      if (event.source !== unrelated.contentWindow) return;
      window.removeEventListener('message', received);
      event.ports[0].close();
      unrelated.remove();
      resolve();
    }
    window.addEventListener('message', received);
    document.body.append(unrelated);
  }));
  expect(await frame.evaluate(() => window.napplet.storage.keys())).toEqual([]);
  expect(await mount.inspect()).toMatchObject({ hellos: 1, closed: [], messages: [{ type: 'storage.keys' }] });
  expect((await drops()).reported).toStrictEqual([
    { type: 'napplet.hello', origin: 'null', reason: 'unregistered-window' },
  ]);
});

test('drop observers share subscriptions and cannot affect sibling frames', async ({ host, page }) => {
  const drops = await observeDrops(page);
  const broken = await host.open({ observer: 'throw' });
  const rejected = await host.open({ observer: 'reject' });
  const first = await host.open({ observer: 'record' });
  const second = await host.open({ observer: 'record' });
  const sibling = await host.open();
  await Promise.all([broken, rejected, first, second, sibling].map(mount => mount.bound()));
  const frame = await sibling.frame();
  expect(await frame.evaluate(() => window.napplet.storage.keys())).toEqual([]);
  expect(await drops()).toEqual({ reported: [], thrown: 0, rejected: 0 });

  // Match the source-less and malformed event vectors in shell-bridge.test.ts.
  const origin = 'https://feed.example.com';
  await page.evaluate(origin => {
    window.dispatchEvent(new MessageEvent('message', {
      origin, source: null, data: { type: 'outbox.subscribe', subId: 's1', filters: [] },
    }));
  }, origin);
  const missing = { type: 'outbox.subscribe', origin, reason: 'no-source-window' };
  expect(await drops()).toStrictEqual({ reported: [missing], thrown: 1, rejected: 1 });
  expect(await page.evaluate(() => Object.isFrozen(window.drops.reported[0]))).toBe(true);

  // Capture the source before a registered fault retires it. Siblings must
  // not mistake the same event for a message from an unknown window.
  await (await first.frame()).evaluate(() => parent.postMessage({ type: 'shell.ready' }, '*'));
  await retired(first, 'window-message');
  const malformed = () => page.evaluate(origin => {
    window.dispatchEvent(new MessageEvent('message', {
      origin, source: window, data: 'not-an-envelope',
    }));
  }, origin);
  await malformed();
  const unknown = { type: undefined, origin, reason: 'unregistered-window' };
  expect(await drops()).toStrictEqual({ reported: [missing, unknown], thrown: 2, rejected: 2 });
  await second.destroy();
  await retired(second, 'host');
  await malformed();
  expect(await drops()).toStrictEqual({ reported: [missing, unknown], thrown: 3, rejected: 3 });
  await broken.destroy();
  await rejected.destroy();
  await malformed();
  expect(await frame.evaluate(() => window.napplet.storage.keys())).toEqual([]);
  expect(await drops()).toStrictEqual({ reported: [missing, unknown], thrown: 3, rejected: 3 });
});

for (const [type, reason] of [['storage.get', 'window-message'], ['napplet.hello', 'second-hello']]) {
  test('a second window-level ' + type + ' retires the document and both ports', async ({ host }) => {
    const mount = await host.open();
    const frame = await mount.frame();
    await mount.bound();
    await frame.evaluate(type => {
      const transfer = new MessageChannel();
      parent.postMessage({ type }, '*', [transfer.port2]);
    }, type);
    await retired(mount, reason);
    const trace = await mount.inspect();
    expect(trace.messages).toEqual([]);
    expect(trace.windowMessages.map(message => message.closed)).toEqual([1, 1]);
  });
}

test('an already claimed port is never rebound or closed by a second presenter', async ({ host, page }) => {
  const mount = await host.open();
  const frame = await mount.frame();
  await mount.bound();
  const empty = await host.fault('<p>Awaiting handoff</p>');
  // Browsers transfer a fresh JS wrapper. Present the exact same object in a
  // synthetic event to exercise the parent's object-identity check directly.
  await page.evaluate(([first, second]) => {
    const claimed = window.harness.mounts.get(first).events[0].ports[0];
    const other = window.harness.mounts.get(second).source;
    // Firefox rejects cross-origin WindowProxy values in MessageEventInit.
    // Set the synthetic event's source separately in all engines.
    const event = new MessageEvent('message', {
      data: { type: 'napplet.hello' }, ports: [claimed],
    });
    Object.defineProperty(event, 'source', { value: other });
    window.dispatchEvent(event);
  }, [mount.slot, empty.slot]);
  await expect(empty.element).toHaveCount(0);
  expect(await empty.inspect()).toMatchObject({ closed: ['invalid-hello'], hellos: 0 });
  expect(await frame.evaluate(() => window.napplet.storage.keys())).toEqual([]);
  expect((await mount.inspect()).windowMessages[0].closed).toBe(0);
});

test('a document replacement cannot inherit the prior binding or affect its successor', async ({ host }) => {
  const window = 'stable';
  const first = await host.open({ window });
  await (await first.frame()).waitForLoadState('load');
  await first.bound();
  await first.element.evaluate(iframe => { iframe.srcdoc = '<p>Unverified replacement</p>'; });
  await retired(first, 'second-load', 'port-closed');
  const next = await host.open({ window });
  const frame = await next.frame();
  await next.bound();
  const message = { type: 'storage.set', id: 'late', key: 'name', value: 'stale' };
  await expect(host.command({ op: 'message', slot: first.slot, message })).resolves.toEqual([]);
  await expect(host.command({ op: 'hello', slot: first.slot })).resolves.toBe(false);
  await expect(host.command({ op: 'close', slot: first.slot })).resolves.toEqual({ retired: false, replies: [] });
  expect(await frame.evaluate(() => window.napplet.storage.getItem('name'))).toBeNull();
});

test('a port failure revokes the frame', async ({ host, page }) => {
  const mount = await host.open();
  await mount.bound();
  await page.evaluate(slot => {
    const port = window.harness.mounts.get(slot).events[0].ports[0];
    port.dispatchEvent(new MessageEvent('messageerror'));
  }, mount.slot);
  await retired(mount, 'port-closed');
});

test('a child browsing context detected during launch prevents a binding', async ({ host }) => {
  const invalid = await host.fault('<p>Awaiting handoff</p>');
  const handle = await invalid.element.elementHandle();
  const child = await handle.contentFrame();
  await child.waitForLoadState('load');
  await child.evaluate(() => {
    document.body.append(document.createElement('iframe'));
    parent.postMessage({ type: 'napplet.hello' }, '*', [new MessageChannel().port2]);
  });
  await retired(invalid, 'nested-context');
  expect(await invalid.inspect()).toMatchObject({
    hellos: 0, windowMessages: [{ ports: 1, closed: 1 }],
  });
});

for (const cause of ['destroy', 'remove', 'pagehide']) {
  test(cause + ' retires the session exactly once and closes its real port', async ({ host, page }) => {
    const mount = await host.open();
    await mount.bound();
    if (cause === 'destroy') await mount.destroy();
    if (cause === 'remove') await mount.element.evaluate(iframe => iframe.remove());
    if (cause === 'pagehide') await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pagehide')));
    await retired(mount, 'host');
    await mount.destroy();
    expect((await mount.inspect()).closed).toEqual(['host']);
  });
}

test('a denied hello drops all pending operations', async ({ host }) => {
  const mount = await host.open({ domains: ['shell'], deny: true });
  await retired(mount, 'host-error');
  expect(await mount.inspect()).toMatchObject({ hellos: 1, accepted: false, messages: [] });
});

test('a late admission cannot resurrect a removed frame', async ({ host }) => {
  const mount = await host.open({ domains: ['shell'], hold: true });
  await expect.poll(mount.inspect).toMatchObject({ hellos: 1, accepted: false });
  await mount.destroy();
  await retired(mount, 'host');
  await mount.resume();
  await expect(host.command({ op: 'hello', slot: mount.slot })).resolves.toBe(false);
  expect(await mount.inspect()).toMatchObject({ messages: [], closed: ['host'] });
});

test('failed WebRTC lockdown stops execution before the first authored script', async ({ host, page }) => {
  const marker = 'probe script executed';
  const observed = [];
  page.on('console', message => { if (message.text() === marker) observed.push(marker); });
  await page.addInitScript(() => {
    if (window !== window.top) Object.defineProperty(window, 'RTCImmutable', { value: class {} });
  });
  const html = probe.replace('<script>', '<script>console.info("' + marker + '");');
  const mount = await host.open({ signed: signedDocument({ html }) });
  await retired(mount, 'invalid-hello');
  expect(observed).toEqual([]);
});

for (const fail of ['hello', 'message']) {
  test('a failed host callback during ' + fail + ' retires the document', async ({ host }) => {
    const mount = await host.open({ domains: ['shell'], fail });
    await retired(mount, 'host-error');
    expect((await mount.inspect()).messages).toEqual([]);
  });
}

test('removing the iframe bars late replies before the mutation observer runs', async ({ host, page }) => {
  const mount = await host.open();
  await mount.bound();
  const sent = await page.evaluate(slot => {
    const { frame } = window.harness.mounts.get(slot);
    frame.iframe.remove();
    return frame.send({ type: 'storage.keys.result', id: 'late', keys: [] });
  }, mount.slot);
  expect(sent).toBe(false);
  await retired(mount, 'host');
});

test('exceeding the deferred queue budget retires the pending registration', async ({ host }) => {
  const mount = await host.open({ hold: true, domains: ['inc'] });
  const frame = await mount.frame();
  await frame.evaluate(() => {
    for (let n = 0; n < 1025; n++) window.napplet.inc.emit('pending');
  });
  await retired(mount, 'deferred-overflow');
  expect((await mount.inspect()).messages).toEqual([]);
});

test('an iframe removed by the embedding component during creation never gets a source', async ({ host, page }) => {
  const doc = await host.prepare();
  const attempt = await page.evaluate(async srcdoc => {
    const { mountNapplet } = await import('/projection.js');
    const events = [];
    class RemovedContainer extends HTMLElement {
      append(child) {
        super.append(child);
        this.remove();
      }
    }
    customElements.define('removed-container', RemovedContainer);
    const container = document.body.appendChild(new RemovedContainer());
    try {
      mountNapplet(container, srcdoc, {
        onHello() { events.push('hello'); },
        onMessage() { events.push('message'); },
        onClose(reason) { events.push(reason); },
      });
    } catch (error) {
      return { events, message: error.message };
    }
  }, doc.srcdoc);
  expect(attempt.events).toEqual(['host-error']);
  expect(attempt.message).toMatch(/could not create/i);
  await expect(page.locator('iframe')).toHaveCount(0);
  await host.command({ op: 'close', slot: doc.slot });
});

test('a detached root and a host that cannot enforce frame policy fail before creation', async ({ host, page }) => {
  const doc = await host.prepare();
  const faults = await page.evaluate(async srcdoc => {
    const { installNappletFramePolicy, mountNapplet } = await import('/projection.js');
    const messages = [];
    function attempt(operation) {
      try {
        operation();
      } catch (error) {
        messages.push(error.message);
      }
    }
    const callbacks = {
      onHello() {}, onMessage() {},
      onClose(reason) { messages.push(reason); },
    };
    attempt(() => installNappletFramePolicy(document.implementation.createHTMLDocument()));
    attempt(() => mountNapplet(document.createElement('main'), srcdoc, callbacks));
    // Emulate a host sanitizer that removes unapproved policy metadata.
    const head = document.head;
    const insert = head.append.bind(head);
    head.append = meta => {
      insert(meta);
      meta.remove();
    };
    attempt(() => mountNapplet(document.querySelector('main'), srcdoc, callbacks));
    return messages;
  }, doc.srcdoc);
  expect(faults).toEqual([
    expect.stringMatching(/live host document/),
    expect.stringMatching(/live container/),
    'host-error',
    expect.stringMatching(/host frame policy/),
  ]);
  await expect(page.locator('iframe')).toHaveCount(0);
  await host.command({ op: 'close', slot: doc.slot });
});

for (const depth of [1, 2]) {
  test('removing a component retires its frame at shadow depth ' + depth, async ({ host, page }) => {
    const mount = await host.open({ shadow: depth });
    await mount.bound();
    await page.locator('main').evaluate(root => root.shadowRoot.firstElementChild.remove());
    await expect(page.locator('main')).toHaveCount(1);
    await retired(mount, 'host');
  });
}

test('the browser transport cannot issue trusted host control commands', async ({ host, page }) => {
  const operations = ['prepare', 'script', 'approvalScript', 'approval'];
  const denied = await page.evaluate(async operations => {
    const results = [];
    for (const op of operations) {
      const response = await fetch('/driver', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ op, request: {} }),
      });
      results.push({ op, status: response.status, reply: await response.json() });
    }
    return results;
  }, operations);
  expect(denied).toEqual(operations.map(op => ({
    op, status: 403, reply: { error: 'Host control denied' },
  })));
  const mount = await host.open();
  await mount.bound();
  expect(mount.slot).toBe(0);
});

test('unexpected ports and malformed envelopes never reach the native dispatcher', async ({ host, page }) => {
  const mount = await host.open();
  const frame = await mount.frame();
  await mount.bound();
  const result = await page.evaluate(slot => {
    const { frame, events } = window.harness.mounts.get(slot);
    const bound = events[0].ports[0];
    const channel = new MessageChannel();
    const attach = new MessageEvent('message', {
      data: { type: 'storage.set', id: 'foreign', key: 'name', value: 'attached' },
      ports: [channel.port2],
    });
    bound.dispatchEvent(attach);
    channel.port1.close();
    const malformed = [null, [], 12, { type: 42 }];
    for (const data of malformed) bound.dispatchEvent(new MessageEvent('message', { data }));
    return {
      closed: window.harness.closedPorts.has(channel.port2),
      admitted: malformed.map(message => frame.send(message)),
    };
  }, mount.slot);
  expect(result).toEqual({ closed: true, admitted: [false, false, false, false] });
  expect(await frame.evaluate(() => window.napplet.storage.getItem('name'))).toBeNull();
  expect(await mount.inspect()).toMatchObject({ messages: [{ type: 'storage.get' }], closed: [] });
});
