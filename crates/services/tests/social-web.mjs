// Run node crates/services/tests/social-web.mjs <built kehto/web root>.
// The test keys and relay are local. Only decrypted results are deterministic.
import { execFileSync } from 'node:child_process';
import { strictEqual } from 'node:assert';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(process.argv[2]);
const reference = execFileSync('git', ['rev-parse', 'HEAD'], {cwd: root, encoding: 'utf8'}).trim();
strictEqual(reference, 'cce65053597a0145130761c2a3689e3a4649d55d');
const {
  createCatalogIntentResolver, createCommonService, createCordnDmAdapter, createDmService,
  createIntentService, createLinkService, createListsService, createNdrDmAdapter, createNip17DmAdapter,
} = await import(pathToFileURL(resolve(root, 'packages/services/dist/index.js')));

const alice = '1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f';
const bob = '4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766';

async function capture(service, requests) {
  const cases = [];
  for (const [type, fields, id = String(cases.length + 1)] of requests) {
    const request = {type, id, ...fields};
    const replies = [];
    service.handleMessage('w', request, response => replies.push(response));
    await new Promise(resolve => setImmediate(resolve));
    cases.push({request, replies});
  }
  return cases;
}

const commonService = createCommonService();
const relays = ['wss://relay.example', 'wss://relay.two'];
const inputs = [
  {type: 'npub', hex: alice}, {type: 'note', hex: bob},
  {type: 'nprofile', pubkey: alice, relays},
  {type: 'nevent', eventId: bob, author: alice, kind: 1, relays},
  {type: 'nevent', eventId: bob, relays: []},
  {type: 'naddr', identifier: '日本', kind: 35129, pubkey: alice, relays},
  {type: 'nrelay', relay: relays[0]},
];
const encoded = await capture(commonService, inputs.map(input => ['common.encodeNip19', {input}]));
const common = encoded.concat(await capture(commonService, [
  ...encoded.map(({replies}) => ['common.decodeNip19', {value: replies[0].value}]),
  ['common.encodeNip19'], ['common.decodeNip19'], ['common.getProfile', {target: 'abc'}],
  ['common.follows'], ['common.follow'], ['common.unfollow'], ['common.react'], ['common.report'],
  ['common.follow.result'],
]));

const bookmarks = {
  list: {type: 'bookmarks'},
  items: [{itemType: 'event', value: bob, relay: 'wss://relay.example'}],
};
const actions = [
  ['lists.supported'], ['lists.add', {...bookmarks, options: {create: true}}],
  ['lists.remove', bookmarks], ['lists.add.result'],
];
const unavailableLists = await capture(createListsService(), actions);
const lists = await capture(createListsService({
  supported: () => [{kind: 10003, type: 'bookmarks', addressable: false, supportedItemTypes: ['event']}],
  add: (_, items) => ({ok: true, eventId: 'add-event', added: items.length}),
  remove: (_, items) => ({ok: true, eventId: 'remove-event', removed: items.length}),
}), actions);

const link = await capture(createLinkService({
  allowedProtocols: ['https:', 'nostr:', 'javascript:'],
  open: ({url}) => ({status: url.protocol === 'https:' ? 'opened' : 'denied'}),
}), [
  ['link.open', {url: 'https://EXAMPLE.COM:443/post/123', options: {label: 'Open'}}],
  ['link.open', {url: 'https://EXAMPLE.COM:443/post/123'}, '1'],
  ['link.open', {url: 'nostr:npub1'}], ['link.open', {url: './relative'}],
  ['link.open', {url: 'JaVaScRiPt:void(0)'}], ['link.open', {url: 'http://example.com/'}],
  ['link.open.result'],
]);

const request = {archetype: 'note', action: 'open', convention: 'napplet:note/open', payload: null};
const entry = {
  id: 'nip5d:35129:aa:primary', title: 'Notes',
  archetypes: {note: {contracts: [{convention: request.convention, params: ['event', 'relay']}]}},
};
const intent = await capture(createIntentService({
  resolver: createCatalogIntentResolver({
    loadCatalog: () => [entry],
    getDefaultHandler: role => role === 'note' ? entry.id : undefined,
    targets: {accept: () => ({completion: Promise.resolve()})},
  }),
  resolveSender: windowId => windowId === 'w' ? 'catalog-source' : undefined,
}), [
  ['intent.available', {archetype: 'note'}], ['intent.available', {archetype: 'feed'}],
  ['intent.handlers'], ['intent.invoke', {request}],
  ['intent.invoke', {request: {...request, handler: 'choose'}}],
  ['intent.invoke', {request: {...request, handler: 'missing'}}],
  ['intent.invoke', {request: {...request, sender: 'forged'}}],
  ['intent.invoke', {request: {...request, action: 'edit'}}],
  ['intent.deliver'], ['intent.changed'],
]);

async function nip17Exchange() {
  const wraps = [];
  const relayPool = {
    publish: event => { wraps.push(event); },
    isAvailable: () => true,
    selectRelayTier: () => ['wss://relay.example'],
    query: async () => wraps,
    subscribe(_, receive) {
      wraps.forEach(receive);
      return {unsubscribe() {}};
    },
  };
  const sender = createNip17DmAdapter({ownerSecretKey: new Uint8Array(32).fill(1), relayPool});
  const receiver = createNip17DmAdapter({ownerSecretKey: new Uint8Array(32).fill(2), relayPool});
  const sent = await sender.send({recipients: [bob], content: 'hello', clientMessageId: 'm1'});
  strictEqual(wraps.length, 2);
  const status = await receiver.status();
  const conversations = await receiver.conversations();
  const page = await receiver.messages({conversationId: sent.message.conversationId});
  const [delivery] = await capture(createDmService({adapter: receiver}), [['dm.subscribe', {}, 's']]);
  strictEqual(delivery.replies.length, 2);
  const self = {recipients: [bob, bob], content: 'self', clientMessageId: 'm2'};
  const archive = await receiver.send(self);
  const owners = wraps.slice(2).map(event => event.tags.find(tag => tag[0] === 'p')[1]);
  return {status, conversations, page, delivery, self: {
    request: self, owners, conversationId: archive.message.conversationId,
  }};
}

async function messaging(adapter, content) {
  const status = await adapter.status();
  const sent = await adapter.send({recipients: [bob], content});
  const conversations = await adapter.conversations();
  const page = await adapter.messages({conversationId: sent.message.conversationId});
  return {status, sent, conversations, page};
}

const ndr = await messaging(createNdrDmAdapter({
  runtime: {
    sendMessage: async () => ({id: 'ndr-rumor-1', created_at: 7}),
    onSessionEvent: () => () => {},
  },
  ownerPubkey: alice,
}), 'hello ndr');
const message = {
  id: 'cordn-1', conversationId: 'group:g', senderPubkey: alice,
  createdAt: 1, content: 'hello cordn', status: 'sent',
};
const cordn = await messaging(createCordnDmAdapter({
  ownerPubkey: alice,
  client: {
    status: () => ({available: true, capabilities: ['group']}),
    send: async () => ({ok: true, message}),
    conversations: () => ({conversations: []}),
    messages: () => ({messages: [message]}),
  },
}), message.content);

const now = Date.now;
try {
  // Match the encrypted web fixture in social_dm.rs without fixing any randomness.
  Date.now = () => 1790337600000;
  const nip17 = await nip17Exchange();
  const wire = {common, unavailableLists, lists, link, intent};
  process.stdout.write(JSON.stringify({reference, wire, nip17, ndr, cordn}, null, 2) + '\n');
} finally {
  Date.now = now;
}
