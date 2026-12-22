import { naddrEncode } from 'nostr-tools/nip19';
import { expect, signedDocument, test } from '../lib/host.mjs';

const convention = 'napplet:profile/open';

test('intent URIs preserve query text and recommend a named handler by naddr', async ({ host, page }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.text().includes('KEHTO_COMPAT_INTENT_OBJECT_INVOKE')) warnings.push(message.text());
  });
  const signed = signedDocument({ dTag: 'profile' });
  const pubkey = signed.event.pubkey;
  const relays = ['wss://relay.example.test'];
  const fragment = naddrEncode({ kind: 35129, pubkey, identifier: 'profile', relays });
  const hint = { address: '35129:' + pubkey + ':profile', relays };
  const mount = await host.open({ signed, domains: ['intent'] });
  const frame = await mount.frame();
  const uri = convention + '?pubkey=' + pubkey + '&name=A+B&count=7&flag=true&value=%E2%9C%93#' + fragment;
  const payload = { pubkey, name: 'A+B', count: '7', flag: 'true', value: '✓' };
  const result = await frame.evaluate(async ({ uri, convention, hint, payload }) => {
    const { intent } = window.napplet;
    const invoked = await intent.invoke(uri);
    const opened = await intent.open(convention, { handlerHint: hint, payload, behavior: { reuse: true } });
    return { invoked, opened, handlers: await intent.handlers() };
  }, { uri, convention, hint, payload });
  const expected = { archetype: 'profile', action: 'open', convention };
  expect(result.invoked).toMatchObject({ ...expected, ok: true });
  expect(result.opened).toMatchObject({ ...expected, ok: true });
  expect(result.handlers).toContainEqual(expect.objectContaining({ archetype: 'profile' }));
  const request = { ...expected, payload, handlerHint: hint };
  expect((await mount.inspect()).messages.slice(0, 2).map(message => message.request)).toEqual([
    request, { ...request, behavior: { reuse: true } },
  ]);
  expect(warnings).toEqual([]);

  await frame.evaluate(async ({ convention, payload }) => {
    const { intent } = window.napplet;
    await intent.invoke({ archetype: 'profile', action: 'open', convention, payload });
    await intent.open('profile', payload, { convention });
  }, { convention, payload });
  expect((await mount.inspect()).messages.slice(-2).map(message => message.request))
    .toEqual(Array(2).fill({ ...expected, payload }));
  expect(warnings).toHaveLength(1);
  expect(warnings[0]).toMatch(/intent\.invoke\(uri, options\).*once per napplet/);
  expect(warnings[0]).not.toContain(pubkey);
});

test('invalid URI combinations and caller-supplied senders are rejected before dispatch', async ({ host }) => {
  const mount = await host.open({ domains: ['intent', 'inc'] });
  const frame = await mount.frame();
  const failures = await frame.evaluate(async uri => {
    const { intent, inc } = window.napplet;
    const cases = [
      () => intent.invoke('napplet:Profile/open'),
      () => intent.invoke(uri + '?name=%ZZ'),
      () => intent.invoke(uri + '?a=0&%61=1'),
      () => intent.invoke(uri + '?missing'),
      () => intent.invoke(uri + '?name=old', { payload: {} }),
      () => intent.invoke(uri + '#other'),
      () => intent.invoke(uri + '#naddr1invalid', { handlerHint: {} }),
      () => intent.invoke(uri, { handlerHint: { address: 'invalid' } }),
      () => intent.invoke(uri, { sender: 'forged' }),
      () => intent.invoke(uri, { handler: '' }),
      () => intent.invoke(uri, { behavior: { focus: 1 } }),
      () => intent.open('napplet:profile/edit'),
      () => inc.on(uri + '?name=old', () => {}),
      () => inc.emit(uri + '?missing'),
    ];
    const failures = cases.map(invoke => {
      try {
        invoke();
        return false;
      } catch (error) {
        return error instanceof TypeError;
      }
    });
    await intent.handlers();
    return failures;
  }, convention);
  expect(failures).toEqual(Array(14).fill(true));
  expect((await mount.inspect()).messages.map(message => message.type)).toEqual(['intent.handlers']);
});
