// Run against a built checkout of kehto/web. The pinned checkout lives in
// the parity workflow. No sockets, real identities or wall-clock results.
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(process.argv[2]);
const servicePath = resolve(root, 'packages/services/dist/index.js');
const {
  createRelayPoolService, createCoordinatedRelay, createCountService,
  createRelayPoolOutboxRouter, createOutboxService,
} = await import(pathToFileURL(servicePath));
const { verifyEvent } = createRequire(servicePath)('nostr-tools');

// Signed once with nostr-tools' finalizeEvent for a test-only identity.
// Storing the signature keeps the parity file identical across invocations.
const event = {
  kind: 1, content: 'kehto relay parity', created_at: 1700000000, tags: [],
  pubkey: '1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f',
  id: '58eece018585cc51858afc4fb0e182f405b583d617cc63bc448901561ec4ccc5',
  sig: '6090386b7d5c265c72dc52fefdb2bb18846dc441f359c5398e869e98e58c2233e2c05fa47537f5102c90cdd0645c98508223f727dd7ea5de3ff461965141c7dd',
};
if (!verifyEvent(event)) throw new Error('test signature does not verify');

const urls = {
  relay: 'wss://notes.example', hint: 'wss://hint.example/path',
  inbox: 'wss://inbox.example', fallback: 'wss://fallback.example',
};
const pool = {
  selectRelayTier: () => [urls.relay, urls.relay],
  selectPublishRelayTier: () => [urls.inbox],
  subscribe(_filters, callback) {
    callback(event);
    callback('EOSE');
    return { unsubscribe() {} };
  },
  publishToRelays: () => {},
  isAvailable: () => true,
};
const router = createRelayPoolOutboxRouter({
  relayPool: {
    subscribe(_filters, _urls, callback) {
      callback(event);
      callback('EOSE');
      return { unsubscribe() {} };
    },
    publish: () => {},
    isAvailable: () => true,
  },
  loadRelayLists: () => new Map([
    [event.pubkey, { read: [urls.inbox], write: [urls.relay] }],
  ]),
  getSignerPubkey: () => event.pubkey,
  signEvent: () => event,
  fallbackRelays: [urls.fallback],
  verifyEvent,
});
const context = {
  async authorizeOperation(_windowId, _operation, _requirements, run) {
    return { status: 'executed', value: await run(new AbortController().signal) };
  },
};
async function capture(service, requests) {
  const cases = [];
  service.onRegistered?.(context);
  for (const request of requests) {
    const replies = [];
    const plan = request.type !== 'relay.close' ? service.planRelayOperation?.('feed', request) : undefined;
    service.handleMessage('feed', request, response => replies.push(response));
    await new Promise(resolve => setImmediate(resolve));
    cases.push({ request, plan, replies });
  }
  service.onWindowDestroyed?.('feed');
  return cases;
}

const filters = [{ kinds: [1] }];
const subscribe = { type: 'relay.subscribe', subId: 'live', filters };
const close = { type: 'relay.close', subId: 'live' };
const relay = await capture(createRelayPoolService(pool), [
  { ...subscribe, relay: urls.hint }, close, subscribe, close,
  { type: 'relay.publish', id: 'send', event },
  { type: 'relay.publishEncrypted', id: 'sealed', event },
  { type: 'relay.publish', id: 'invalid' },
]);
const coordinated = await capture(createCoordinatedRelay({
  relayPool: pool,
  cache: { isAvailable: () => false },
}), [subscribe, close]);
const count = await capture(createCountService({
  count: ({ filters }) => ({ ok: true, count: filters.length, approximate: false }),
}), [
  { type: 'count.query', id: 'or', filters: [...filters, { kinds: [7] }] },
  { type: 'count.query', id: 'invalid', filters: [] },
]);
const outbox = await capture(createOutboxService({ router }), [
  { type: 'outbox.resolveRelays', id: 'write', target: { pubkey: event.pubkey, direction: 'write' } },
  { type: 'outbox.resolveRelays', id: 'unknown', target: { authors: ['unknown'] } },
  { type: 'outbox.getEvent', id: 'one', eventId: event.id, options: { author: event.pubkey } },
  { type: 'outbox.query', id: 'read', filters, options: { authors: [event.pubkey], relays: [urls.hint] } },
  { type: 'outbox.query', id: 'empty', filters: [] },
  { type: 'outbox.subscribe', subId: 'live', filters },
  { type: 'outbox.close', subId: 'live' },
  { type: 'outbox.publish', id: 'send', event: { kind: 1, content: event.content, tags: [], created_at: event.created_at },
    options: { toInboxes: [event.pubkey], relays: [urls.hint, urls.relay] } },
]);

// A seed EOSE cannot finish a trusted read while the author index is pending.
const routes = [];
const arrivals = [];
let provideLists;
const pendingLists = new Promise(resolve => { provideLists = resolve; });
const delayedRouter = createRelayPoolOutboxRouter({
  relayPool: {
    subscribe(_filters, [url], callback, origin, authors) {
      routes.push({ url, origin, authors });
      callback(event);
      callback('EOSE');
      return { unsubscribe() {} };
    },
    isAvailable: () => true,
  },
  loadRelayLists: () => pendingLists,
  fallbackRelays: [urls.fallback],
  verifyEvent,
});
const stream = delayedRouter.queryStream(filters, { authors: [event.pubkey] }, {
  event: result => arrivals.push(result),
});
await new Promise(resolve => setImmediate(resolve));
provideLists(new Map([[event.pubkey, { read: [urls.inbox], write: [urls.relay] }]]));
const discovery = { routes, arrivals, result: await stream.result };

process.stdout.write(JSON.stringify({ event, urls, relay, coordinated, count, outbox, discovery }, null, 2) + '\n');
