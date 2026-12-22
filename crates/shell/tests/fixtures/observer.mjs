// Drive kehto/web's worker with its real host link and applet port.
import assert from 'node:assert/strict';
import { on } from 'node:events';

const sent = [];

export function setupRuntimeWorker() {
  return {
    onSendToNapplet(windowId, message) {
      sent.push({ windowId, message });
      if (message.type === 'shell.init') throw new Error('diagnostic failure');
    },
  };
}

export async function observeWorker(shell, signed) {
  const link = new MessageChannel();
  const app = new MessageChannel();
  const stop = shell.startRuntimeWorker(link.port2);
  const signal = AbortSignal.timeout(10000);
  const windowId = 'view';
  const controls = on(link.port1, 'message', { signal });
  const applet = on(app.port1, 'message', { signal });
  const receive = async stream => (await stream.next()).value[0];
  const control = async (message, expected, ports) => {
    link.port1.postMessage(message, ports);
    let reply = await receive(controls);
    while (reply.t === 'activity') reply = await receive(controls);
    assert.equal(reply.t, expected, JSON.stringify(reply));
  };
  try {
    await control({
      t: 'init', setupModule: import.meta.url,
      policy: { ...shell.DEFAULT_RUNTIME_WORKER_POLICY, activityIntervalMs: 0 },
      services: [], placed: [], persisted: [],
      mainOnly: { permissions: false, legacyFirewall: false, filterNappletMessage: false },
      snapshot: {
        userPubkey: null, hasSigner: false, nappUpdateBehavior: 'banner',
        relayConfig: { discovery: [], super: [], outbox: [] },
        nip66Suggestions: null, defaultRelayTier: [], relayPoolAvailable: false,
        workerRelayAvailable: false, workerRelayCount: false, relayPoolCount: false,
        dmAvailable: false, observers: [],
      },
    }, 'ready');
    const tags = Object.fromEntries(signed.tags);
    await control({
      t: 'bind', port: app.port2, windowId, registration: {
        registrationId: 1, origin: 'null', dTag: tags.d, aggregateHash: tags.x,
        environment: { capabilities: { domains: ['shell', 'theme'] }, services: [] },
      },
    }, 'bound', [app.port2]);
    const ready = { type: 'shell.ready', windowId: 'forged' };
    app.port1.postMessage(ready);
    const init = await receive(applet);
    app.port1.postMessage(ready);
    app.port1.postMessage({ type: 'theme.get', id: 'style', windowId: 'forged' });
    const result = await receive(applet);
    link.port1.postMessage({
      t: 'publish', kind: 'theme',
      envelope: { type: 'theme.changed', theme: { colors: { background: '#222', text: '#fff', primary: '#aaa' } } },
    });
    const push = await receive(applet);
    await control({ t: 'revoke', windowId, reason: 'host' }, 'revoked');
    assert.deepEqual(sent, [init, result, push].map(message => ({ windowId, message })));
    return sent.splice(0);
  } finally {
    await controls.return();
    await applet.return();
    stop();
    link.port1.close();
    link.port2.close();
    app.port1.close();
  }
}
