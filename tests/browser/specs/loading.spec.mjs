import { expect, probe, signedDocument, test } from '../lib/host.mjs';

test('classic and module scripts see the same isolated, explicitly granted namespace', async ({ host, page }) => {
  const domains = ['shell', 'storage'];
  const mount = await host.open({ domains });
  const frame = await mount.frame();
  const expected = { domains, origin: 'null', referrer: '', nostr: 'undefined', rtc: [] };
  expect(await frame.evaluate(() => [window.classic, window.moduleStart])).toEqual([expected, expected]);
  await expect(mount.element).toHaveAttribute('sandbox', 'allow-scripts');
  await expect(mount.element).toHaveAttribute('referrerpolicy', 'no-referrer');
  expect(await mount.element.getAttribute('src')).toBeNull();
  const permissions = await mount.element.getAttribute('allow');
  for (const policy of ['gamepad', 'hid', 'usb', 'serial', 'bluetooth']) {
    expect(permissions).toContain(policy + " 'none'");
  }
  expect(frame.url()).toBe('about:srcdoc');
  await expect(frame.locator('body')).toHaveText('Kehto · käynnistys');
  await expect(page.locator('head > meta[http-equiv="Content-Security-Policy"]'))
    .toHaveAttribute('content', "frame-src 'none'");
  const policy = await frame.evaluate(() => {
    const meta = document.head.firstElementChild;
    return { tag: meta.tagName, type: meta.httpEquiv, content: meta.content };
  });
  expect(policy).toMatchObject({ tag: 'META', type: 'Content-Security-Policy' });
  expect(policy.content).toContain("connect-src 'none'");
  expect(policy.content).toContain("'wasm-unsafe-eval'");
  expect(policy.content).not.toContain("'unsafe-eval'");
});

test('the browser blocks direct storage, nested frames and networking while allowing Wasm', async ({ host }) => {
  const frame = await (await host.open()).frame();
  const result = await frame.evaluate(async () => {
    function blocked(operation) {
      try {
        operation();
        return false;
      } catch {
        return true;
      }
    }
    const violations = [];
    document.addEventListener('securitypolicyviolation', event => violations.push(event.effectiveDirective));
    const local = blocked(() => localStorage.getItem('key'));
    const session = blocked(() => sessionStorage.getItem('key'));
    const indexed = blocked(() => indexedDB.open('kehto-browser-probe'));
    blocked(() => document.body.append(document.createElement('iframe')));
    const network = await fetch('https://kehto.test/forbidden').then(() => false, () => true);
    const wasm = await WebAssembly.instantiate(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
    window.violations = violations;
    return { local, session, indexed, network, wasm: Boolean(wasm.instance), children: window.length };
  });
  expect(result).toEqual({ local: true, session: true, indexed: true, network: true, wasm: true, children: 0 });
  await expect.poll(() => frame.evaluate(() => window.violations)).toContain('connect-src');
});

test('signature, exact signed bytes and declared child contexts are checked before mounting', async ({ host, page }) => {
  const { event, html } = signedDocument();
  const attempts = [
    { event: { ...event, sig: '0'.repeat(128) }, html },
    { event, html: html + '\n' },
    signedDocument({ html: probe + '<iframe srcdoc="unverified"></iframe>' }),
  ];
  for (const invalid of attempts) {
    await expect(host.command({
      op: 'prepare', window: 'rejected', domains: [], event: invalid.event, html: invalid.html,
    })).rejects.toThrow();
    await expect(page.locator('iframe')).toHaveCount(0);
  }
  // The rejected attempts must leave the same host window reusable.
  const mount = await host.open({ window: 'rejected', domains: [] });
  const frame = await mount.frame();
  expect(await frame.evaluate(() => window.classic.domains)).toEqual([]);
  await mount.bound();
});

test('a UTF-8 byte order mark participates in verification before text decoding', async ({ host }) => {
  // Kehto Web's TextDecoder strips the leading mark only after verifying the
  // artifact hash. A decoded equivalent must still fail as a byte substitute.
  const signed = signedDocument({ html: '\uFEFF' + probe });
  await expect(host.prepare({ signed: { ...signed, html: probe } })).rejects.toThrow();
  const doc = await host.prepare({ signed });
  expect(doc.artifactHash).toBe(signed.hash);
  expect(doc.srcdoc.startsWith('<!doctype html>')).toBe(true);
  const mounted = await host.mount(doc);
  const frame = await mounted.frame();
  await mounted.bound();
  expect(await frame.evaluate(() => [document.compatMode, window.classic.domains]))
    .toEqual(['CSS1Compat', ['storage']]);
  await expect(frame.locator('body')).toHaveText('Kehto · käynnistys');
});

for (const timing of ['before', 'after']) {
  test('the embedding document blocks a network navigation ' + timing + ' first load', async ({ host, page }) => {
    const target = 'https://kehto.test/blocked-navigation';
    const html = timing === 'before'
      ? probe.replace('<script>', '<script>location.href = "' + target + '"</script><script>')
      : probe;
    const mount = await host.open({ signed: signedDocument({ html }) });
    if (timing === 'after') {
      const frame = await mount.frame();
      await frame.waitForLoadState('load');
      await frame.evaluate(url => { location.href = url; }, target);
    }
    await expect.poll(() => page.evaluate(() => window.harness.violations))
      .toContainEqual({ directive: 'frame-src', blocked: target });
  });
}

test('policy helpers distinguish effective locks and preserve unrelated permissions', async ({ host, page }) => {
  const policies = await page.evaluate(async () => {
    const {
      NAPPLET_FRAME_POLICY, NAPPLET_REFERRER_POLICY,
      hasNappletFramePolicy, assertNappletFramePolicy, installNappletFramePolicy,
      denyNappletControllerAccess, denyNappletReferrer,
      hasNappletReferrerPolicy, hasNappletReferrerPolicyMeta,
    } = await import('/projection.js');
    const doc = document.implementation.createHTMLDocument();
    const meta = doc.head.appendChild(doc.createElement('meta'));
    meta.httpEquiv = 'Content-Security-Policy';
    function check(content) {
      meta.content = content;
      const detected = hasNappletFramePolicy(doc);
      try {
        assertNappletFramePolicy(doc);
        return { detected, accepted: true };
      } catch (error) {
        return { detected, error: error.message };
      }
    }
    const missing = check("default-src 'none'");
    const conflicting = check("frame-src *; frame-src 'none'");
    const locked = check("script-src 'self', FRAME-SRC   'NONE'; frame-src *");
    const initial = [hasNappletFramePolicy(), hasNappletReferrerPolicyMeta(doc)];
    installNappletFramePolicy();
    assertNappletFramePolicy();
    const installed = [hasNappletFramePolicy(), hasNappletReferrerPolicyMeta()];

    const frame = doc.createElement('iframe');
    frame.allow = 'fullscreen; gamepad *; hid *; usb *';
    const before = hasNappletReferrerPolicy(frame);
    denyNappletReferrer(frame);
    denyNappletControllerAccess(frame);
    denyNappletControllerAccess(frame);
    return {
      constants: [NAPPLET_FRAME_POLICY, NAPPLET_REFERRER_POLICY],
      missing, conflicting, locked, initial, installed,
      before, after: hasNappletReferrerPolicy(frame), permissions: frame.allow,
    };
  });
  const denied = { detected: false, error: expect.stringMatching(/Missing frame-src lock/) };
  expect(policies).toEqual({
    constants: ["frame-src 'none'", 'no-referrer'],
    missing: denied, conflicting: denied,
    locked: { detected: true, accepted: true },
    initial: [false, false], installed: [true, true],
    before: false, after: true,
    permissions: "fullscreen; gamepad 'none'; hid 'none'; usb 'none'",
  });
  const mount = await host.open();
  await mount.bound();
  await expect(page.locator('head > meta[http-equiv="Content-Security-Policy"]')).toHaveCount(1);
});

test('inert parsing spots frames and resource hints without running authored markup', async ({ host, page }) => {
  const nested = '<svg><foreignObject><template><iframe></iframe></template></foreignObject></svg>';
  const hinted = '<template><link rel="alternate PreConnect" href="/unexpected"></template>';
  const detected = await page.evaluate(async ({ nested, hinted }) => {
    const {
      nappletMarkupHasFrame, nappletMarkupHasResourceHint,
      assertNappletHasNoFrame, assertNappletHasNoResourceHint,
    } = await import('/projection.js');
    window.effects = [];
    customElements.define('author-element', class extends HTMLElement {
      constructor() {
        super();
        window.effects.push('constructor');
      }
    });
    const text = '<link><img src="/unexpected"><author-element></author-element>' +
      '<script>window.effects.push("script")</script><textarea><iframe></textarea>';
    const cases = [null, text, nested, hinted];
    const results = cases.map(html => [
      nappletMarkupHasFrame(html), nappletMarkupHasResourceHint(html),
    ]);
    const failures = [];
    for (const html of cases) {
      try {
        assertNappletHasNoFrame(html);
        assertNappletHasNoResourceHint(html);
      } catch (error) {
        failures.push(error.message);
      }
    }
    return { results, failures, effects: window.effects };
  }, { nested, hinted });
  const frameError = /nested browsing context/;
  const hintError = /prohibited resource hint/;
  expect(detected).toEqual({
    results: [[false, false], [false, false], [true, false], [false, true]],
    failures: [expect.stringMatching(frameError), expect.stringMatching(hintError)],
    effects: [],
  });
  await expect(host.fault(nested)).rejects.toThrow(frameError);
  await expect(host.fault(hinted)).rejects.toThrow(hintError);
  await expect(page.locator('iframe')).toHaveCount(0);
});

test('dynamic markup guards reject nested documents and network hints but preserve ordinary DOM work', async ({ host }) => {
  const frame = await (await host.open()).frame();
  const result = await frame.evaluate(() => {
    const html = 'http://www.w3.org/1999/xhtml';
    const parser = new DOMParser();
    const link = document.createElement('link');
    const rel = document.createAttribute('rel');
    rel.value = 'alternate';
    link.setAttributeNode(rel);
    link.rel = 'alternate';
    link.relList.value = 'alternate';
    link.relList.add('stylesheet');
    const attr = link.getAttributeNode('rel');
    const cases = {
      element: () => document.createElement('iframe'),
      namespace: () => document.createElementNS(html, 'iframe'),
      document: () => document.implementation.createDocument(html, 'object'),
      nested: () => parser.parseFromString('<template><iframe></iframe></template>', 'text/html'),
      hint: () => parser.parseFromString('<template><link rel="preconnect"></template>', 'text/html'),
      property: () => { link.rel = 'dns-prefetch'; },
      token: () => link.relList.add('preconnect'),
      tokenValue: () => { link.relList.value = 'preconnect'; },
      attribute: () => link.setAttribute('rel', 'alternate PRERENDER'),
      namespacedAttribute: () => link.setAttributeNS(null, 'rel', 'dns-prefetch'),
      value: () => { attr.value = 'preconnect'; },
      nodeValue: () => { attr.nodeValue = 'dns-prefetch'; },
      textContent: () => { attr.textContent = 'prerender'; },
    };
    const policy = window.trustedTypes?.defaultPolicy;
    if (policy) {
      cases.trustedFrame = () => policy.createHTML('<iframe></iframe>');
      cases.trustedHint = () => policy.createHTML('<template><link rel="preconnect"></template>');
      cases.defaultPolicy = () => window.trustedTypes.createPolicy('default', {});
      const formatter = window.trustedTypes.createPolicy('formatter', {
        createHTML: input => input.trim(),
      });
      cases.absentCallback = () => formatter.createScript('unused');
      if (!Object.isFrozen(formatter) || formatter.createHTML(' text ') !== 'text') {
        throw new Error('Named policy did not preserve the formatter');
      }
      if (String(policy.createScript('42')) !== '42' || String(policy.createScriptURL('#local')) !== '#local') {
        throw new Error('Policy changed a script value');
      }
      const template = document.createElement('template');
      template.innerHTML = policy.createHTML('<strong>Allowed</strong>');
    }
    const accepted = [];
    for (const [name, attempt] of Object.entries(cases)) {
      try {
        attempt();
        accepted.push(name);
      } catch (error) {
        if (!(error instanceof TypeError)) throw error;
      }
    }
    const normal = parser.parseFromString('<p>Allowed</p>', 'text/html');
    return {
      accepted, rel: link.rel, text: normal.body.textContent,
      element: document.createElementNS(html, 'strong').localName,
      root: document.implementation.createDocument(html, 'section').documentElement.localName,
    };
  });
  expect(result).toEqual({ accepted: [], rel: 'alternate stylesheet', text: 'Allowed', element: 'strong', root: 'section' });
});
