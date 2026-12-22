import { expect, signedDocument, test } from '../lib/host.mjs';

const button = (root, name) => root.getByRole('button', { name, exact: true });
const role = (page, name) => page.getByRole('region', { name, exact: true });
const command = (host, request) => host.command({ op: 'approval', request });

// Only management callbacks cross this test binding. Issuance, answers,
// failure injection and ticket retirement all stay in the Node driver.
async function connect(page, host) {
  await page.exposeBinding('manage', ({ frame }, message) => {
    if (frame !== page.mainFrame() || frame.url() !== 'https://kehto.test/') {
      throw new Error('Untrusted document');
    }
    return command(host, { kind: 'manage', command: message });
  });
  await page.evaluate(async () => {
    const { connectBrowserApprovalUi, BROWSER_APPROVAL_UI_STYLES, DEFAULT_PROMPT_OPEN_ORIGINS } =
      await import('/approval.js');
    const style = document.createElement('style');
    style.textContent = BROWSER_APPROVAL_UI_STYLES;
    document.head.append(style);
    const dialogs = document.createElement('aside');
    document.body.append(dialogs);
    const events = window.events = {
      answers: [], removed: [], rules: 0, health: [], limit: DEFAULT_PROMPT_OPEN_ORIGINS,
    };
    window.ui = await connectBrowserApprovalUi({
      mount: document.querySelector('main'), promptMount: dialogs,
      labelForPrincipal: () => 'Catalog <script>probe</script>',
      exchange: async action => {
        if (events.disconnected) throw new Error('Host closed');
        const result = await window.manage(action);
        if (events.hold) await new Promise(resolve => { events.release = resolve; });
        events.state = result;
        return result;
      },
      async onGrantRevoked(grant, durable) {
        events.removed.push({ id: grant.id, durable });
        if (events.rejectObserver) throw new Error('Rejected observer');
      },
      onRulesChanged: () => events.rules++,
      onStorageStateChanged: available => events.health.push(available),
      onAnswer(answer, gesture) {
        events.answers.push({ ...answer, gesture, frozen: Object.isFrozen(answer) });
        throw new Error('Broken observer');
      },
    });
  });
  const dialog = page.locator('aside dialog');
  const grants = role(page, 'Firewall grants');
  const rules = role(page, 'Default rules');
  const refresh = () => page.evaluate(() => window.ui.refresh());
  const state = () => page.evaluate(() => window.events.state);
  async function prompt({ prompt: snapshot }) {
    expect(snapshot).toBeDefined();
    await page.evaluate(input => {
      window.reply = window.ui.prompt(input);
      // A caller mutating a display copy cannot change the outstanding answer.
      input.request.requestId = 'replaced';
    }, snapshot);
    await expect(dialog).toBeVisible();
    await expect(button(dialog, 'Deny')).toBeFocused();
    await expect(dialog.locator('strong')).toHaveText('Catalog <script>probe</script>');
    await expect(dialog.locator('script')).toHaveCount(0);
  }
  async function answer(choice) {
    await button(dialog, choice).click();
    const reply = await page.evaluate(() => window.reply);
    const outcome = await command(host, { kind: 'answer', reply });
    await refresh();
    return outcome;
  }
  return { dialog, grants, rules, refresh, state, prompt, answer };
}

test('launch prompts gate real Rust preparation and keep a declined optional interface out', async ({ page, host }) => {
  const panel = await connect(page, host);
  const { html, event, hash } = signedDocument({ required: ['theme'], optional: ['storage'] });
  const begin = await command(host, { kind: 'launch', html, event });
  expect(begin.prompt.request.principal.artifactHash).toBe(hash);
  expect(begin.prompt.allowLifetimes).toEqual(['session', 'persistent']);
  await panel.prompt(begin);
  await expect(panel.dialog).toContainText('Allow access to theme?');
  await expect(panel.dialog.getByRole('checkbox')).toHaveCount(0);
  await expect(button(panel.dialog, 'Just this once')).toHaveCount(0);
  await panel.dialog.getByText('Technical identity').click();
  await expect(panel.dialog).toContainText(event.pubkey);
  await expect(panel.dialog).toContainText(hash);
  const optional = await panel.answer('Allow');
  await panel.prompt(optional);
  await expect(panel.dialog).toContainText('Use the storage interface');
  const prepared = await panel.answer('Deny');
  expect(prepared.bound).toBe(true);
  expect(prepared.domains).toContain('theme');
  expect(prepared.domains).not.toContain('storage');
  const events = await page.evaluate(() => window.events);
  expect(events.limit).toBe(5);
  expect(events.answers).toEqual([
    { effect: 'allow', lifetime: 'session', gesture: true, frozen: true },
    { effect: 'deny', lifetime: 'once', gesture: true, frozen: true },
  ]);
  expect(events.state.grants).toHaveLength(1);
  expect(events.state.grants[0].permission.domain).toBe('theme');
  expect(await command(host, { kind: 'bound' })).toBe(true);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.evaluate(() => { window.events.rejectObserver = true; });
  await button(panel.grants, 'Clear all grants').click();
  await expect(panel.grants).toContainText('No grants yet.');
  expect(await command(host, { kind: 'bound' })).toBe(false);
  await panel.refresh();
  await expect(panel.grants.getByRole('alert', { includeHidden: true })).toBeEmpty();
  expect(errors).toEqual([]);
});

test('one-time access is consumed, stale tickets and tampered artifacts cannot mint grants', async ({ page, host }) => {
  const panel = await connect(page, host);
  const { html, event } = signedDocument();
  await expect(command(host, { kind: 'start', html: html + '!', event })).rejects.toThrow();
  const start = await command(host, { kind: 'start', html, event });
  await panel.prompt(start);
  await expect(button(panel.dialog, 'Just this once')).toHaveAttribute('aria-pressed', 'true');
  expect(await panel.answer('Allow')).toEqual({ authorized: true });
  expect((await panel.state()).grants).toEqual([]);
  await panel.prompt(await command(host, { kind: 'ask' }));
  await button(panel.dialog, 'Always').click();
  await command(host, { kind: 'retire' });
  expect(await panel.answer('Allow')).toEqual({ failure: 'cancelled' });
  expect((await panel.state()).grants).toEqual([]);
  const reply = await page.evaluate(() => window.reply);
  await expect(command(host, { kind: 'answer', reply })).rejects.toThrow('no outstanding prompt');
});

test('a failed durable revocation closes the gate until Retry saves the live snapshot', async ({ page, host }) => {
  const panel = await connect(page, host);
  await panel.prompt(await command(host, { kind: 'start', ...signedDocument() }));
  await button(panel.dialog, 'Always').click();
  expect(await panel.answer('Allow')).toEqual({ authorized: true });
  const [record] = (await panel.state()).grants;
  expect(record.lifetime).toBe('persistent');
  expect(await command(host, { kind: 'ask' })).toEqual({ authorized: true });
  const domain = panel.grants.locator('details.kehto-fw-domain');
  await domain.locator(':scope > summary').click();
  const grant = domain.locator('details.kehto-fw-grant');
  await grant.evaluate(item => {
    window.toggled = new Promise(resolve => item.addEventListener('toggle', () => resolve(), { once: true }));
  });
  await grant.locator('summary').click();
  await page.evaluate(() => window.toggled);
  await expect(grant.getByText('Allowed · Always')).toBeVisible();
  await panel.refresh();
  await expect(grant).toHaveJSProperty('open', true);
  await command(host, { kind: 'fail', storage: true, rules: false });
  await button(grant, 'Revoke access exact:storage').click();
  await expect(panel.grants.getByRole('alert')).toContainText('save-failed');
  expect((await panel.state()).grants).toEqual([]);
  expect(await page.evaluate(() => window.events.removed)).toEqual([{ id: record.id, durable: false }]);
  const retry = button(panel.grants, 'Retry permission storage');
  await expect(retry).toBeVisible();
  await command(host, { kind: 'fail', storage: false, rules: false });
  await retry.click();
  await expect(retry).toBeHidden();
  await expect(panel.grants.getByRole('alert', { includeHidden: true })).toBeEmpty();
  expect((await panel.state()).available).toBe(true);
  expect(await page.evaluate(() => window.events.health)).toContain(false);
  await panel.prompt(await command(host, { kind: 'ask' }));
  expect(await panel.answer('Deny')).toEqual({ failure: 'denied' });
});

test('standing choices stay scoped to the verified subject and the rule editor changes native policy', async ({ page, host }) => {
  const panel = await connect(page, host);
  const start = await command(host, { kind: 'start', ...signedDocument() });
  const key = start.prompt.request.principal.manifestKey;
  await panel.prompt(start);
  await panel.dialog.getByRole('checkbox').check();
  await expect(button(panel.dialog, 'Always')).toBeDisabled();
  expect(await panel.answer('Allow')).toEqual({ authorized: true });
  expect((await panel.state()).rules.napplets[key].domains.storage).toBe('allow');
  expect((await panel.state()).grants[0].lifetime).toBe('session');
  await button(panel.grants, 'Clear all grants').click();
  await expect(panel.grants).toContainText('No grants yet.');
  expect(await command(host, { kind: 'ask' })).toEqual({ authorized: true });
  await button(panel.rules, 'Restore defaults').click();
  await expect(panel.rules.getByLabel(/Action for storage/)).toHaveCount(0);
  await panel.prompt(await command(host, { kind: 'ask' }));
  await panel.dialog.getByRole('checkbox').check();
  expect(await panel.answer('Deny')).toEqual({ failure: 'denied' });
  expect((await panel.state()).rules.napplets[key].domains.storage).toBe('deny');
  expect(await command(host, { kind: 'ask' })).toEqual({ failure: 'denied' });
  expect(await page.evaluate(() => window.events.rules)).toBe(3);
  const other = await command(host, { kind: 'start', ...signedDocument({ publisher: 1 }) });
  await panel.prompt(other);
  expect(await panel.answer('Deny')).toEqual({ failure: 'denied' });
});

test('conflicts, failed rule writes and a disconnected parent never appear as accepted edits', async ({ page, host }) => {
  const panel = await connect(page, host);
  const fallback = panel.rules.getByLabel('Action for Everything else, all');
  // Another view has already refreshed and invalidated this rendered revision.
  await command(host, { kind: 'manage', command: { action: 'refresh' } });
  await fallback.selectOption('allow');
  await expect(panel.grants.getByRole('alert')).toContainText('Permissions changed');
  await expect(fallback).toHaveValue('ask');
  await command(host, { kind: 'fail', storage: false, rules: true });
  await fallback.selectOption('deny');
  await expect(panel.grants.getByRole('alert')).toContainText('could not be saved');
  await expect(fallback).toHaveValue('ask');
  expect(await page.evaluate(() => window.events.rules)).toBe(0);
  await page.evaluate(() => { window.events.disconnected = true; });
  await fallback.selectOption('allow');
  await expect(panel.grants.getByRole('alert')).toContainText('Reconnect to the host');
  await expect(fallback).toHaveValue('ask');
  await page.evaluate(() => {
    window.events.disconnected = false;
    window.events.hold = true;
    window.inFlight = window.ui.refresh();
  });
  await page.waitForFunction(() => window.events.release);
  await page.evaluate(async () => {
    window.ui.destroy();
    window.events.release();
    await window.inFlight;
    await window.ui.refresh();
  });
  await expect(page.locator('.kehto-approval-ui')).toHaveCount(0);
});

test('the management callback refuses a signed child even when the frame knows the current revision', async ({ page, host }) => {
  const panel = await connect(page, host);
  const mounted = await host.open();
  await mounted.bound();
  const child = await mounted.frame();
  const { revision } = await panel.state();
  const denied = await child.evaluate(async revision => {
    try {
      await window.manage({ action: 'clear', revision });
      return false;
    } catch (error) {
      return /Untrusted document/.test(error.message);
    }
  }, revision);
  expect(denied).toBe(true);
  await panel.rules.getByLabel('Action for Everything else, all').selectOption('deny');
  await expect.poll(async () => (await panel.state()).rules.default).toBe('deny');
  await mounted.destroy();
});

// Exercise the unmodified synchronous API surface as a separate consumer.
// Copy a real browser prompt, then vary presentation options independently of
// the permission manager. No synthetic display scope is ever executed.
async function direct(page, host, withRules = false) {
  const { prompt } = await command(host, { kind: 'start', ...signedDocument() });
  await command(host, { kind: 'answer', reply: {
    requestId: prompt.request.requestId, answer: { effect: 'cancel' }, asRule: false,
  } });
  await page.evaluate(async ({ prompt, withRules }) => {
    const { createBrowserApprovalUi } = await import('/approval.js');
    const state = window.web = {
      prompt, removed: [], answers: [], limit: 1, offline: false, accessible: true,
      rules: { version: 1, default: 'allow', domains: {}, operations: {}, napplets: {} },
    };
    const live = state.live = {
      available: true, grants: [], principals: [prompt.request.principal],
      revoke(id) {
        this.grants = this.grants.filter(grant => grant.id !== id);
        return this.available = !state.offline;
      },
      clear() {
        this.grants = [];
        return this.available = !state.offline;
      },
      retryPersistence() {
        return this.available = !state.offline;
      },
    };
    const picker = window.ui = createBrowserApprovalUi({
      mount: document.querySelector('main'),
      labelForPrincipal: principal => principal.kind === 'verified' ? 'Notes' : 'Preview',
      getPermissions: () => state.accessible ? live : undefined,
      rules: withRules ? {
        get: () => state.rules,
        set(next) {
          if (state.offline) throw new Error('storage offline');
          state.rules = next;
        },
      } : undefined,
      openOriginLimit: () => {
        if (state.offline) throw new Error('no preferences');
        return state.limit;
      },
      onGrantRevoked(grant, durable) {
        state.removed.push({ id: grant.id, durable, left: live.grants.length });
      },
      onAnswer(answer, gesture) {
        state.answers.push({ ...answer, gesture });
        // An observer cannot replace the decision or turn a denial into an allow.
        Object.assign(answer, { effect: 'allow' });
      },
    });
    state.ask = (missing = prompt.missing, signal = new AbortController().signal) =>
      picker.prompt({ ...prompt, missing, signal });
  }, { prompt, withRules });
  return { dialog: page.getByRole('dialog'), grants: role(page, 'Firewall grants') };
}

const network = (value, operation = 'network.connect-src') => ({
  domain: operation.split('.')[0], category: 'network', operation, scope: { kind: 'origin', value },
});

test('direct directives, mediated origins and bounded disclosure remain distinct in the dialog', async ({ page, host }) => {
  const { dialog } = await direct(page, host);
  const api = 'https://api.example.test';
  const cdn = 'https://cdn.example.test';
  const directAccess = [network(api), network(api, 'network.script-src')];
  const mediated = [network(api, 'resource.bytes'), network(cdn, 'resource.bytes')];
  const ask = async missing => page.evaluate(items => { window.response = window.web.ask(items); }, missing);
  const response = () => page.evaluate(() => window.response);
  await page.evaluate(() => {
    const prior = document.createElement('button');
    prior.textContent = 'Previous';
    document.body.append(prior);
    prior.focus();
  });
  await ask(directAccess);
  await expect(dialog).toContainText('Allow direct network access?');
  await expect(dialog).toContainText('Connect directly (connect-src, script-src)');
  await expect(dialog).toContainText('outside parent mediation and rate limits');
  await expect(dialog.locator('code')).toHaveText(api);
  await page.keyboard.press('Escape');
  expect(await response()).toEqual({ effect: 'cancel' });
  await expect(button(page, 'Previous')).toBeFocused();
  await ask(mediated);
  await expect(dialog).toContainText('Fetch — contact 2 origins');
  const group = dialog.locator('.kehto-approval-origins');
  await expect(group).toHaveJSProperty('open', false);
  await group.getByText('Show all 2').click();
  await expect(group.locator('code')).toHaveText([api, cdn]);
  await button(dialog, 'Deny').click();
  expect(await response()).toEqual({ effect: 'deny', lifetime: 'once' });
  await page.evaluate(() => { window.web.offline = true; });
  await ask([...directAccess, ...mediated, network(api, 'link.open')]);
  await expect(dialog).toContainText('Allow 4 operations?');
  await expect(group).toHaveJSProperty('open', true);
  await dialog.evaluate(dialog => dialog.close());
  expect(await response()).toEqual({ effect: 'cancel' });
  await ask([network(api, 'link.open')]);
  await expect(dialog).toContainText('Open an external link?');
  await button(dialog, 'Allow').click();
  expect(await response()).toEqual({ effect: 'allow', lifetime: 'once' });
});

test('raw prompt rules remember operation choices even if an observer throws', async ({ page, host }) => {
  const { dialog, grants } = await direct(page, host, true);
  const ask = () => page.evaluate(item => { window.response = window.web.ask([item]); }, network('https://api.example.test', 'link.open'));
  await ask();
  await dialog.getByRole('checkbox').check();
  await button(dialog, 'Deny').click();
  const result = await page.evaluate(async () => {
    const answer = await window.response;
    const principal = window.web.prompt.request.principal;
    return { answer, rule: window.web.rules.napplets[principal.manifestKey].operations['link.open'] };
  });
  expect(result).toEqual({ answer: { effect: 'deny', lifetime: 'once' }, rule: 'deny' });
  await page.evaluate(() => { window.web.offline = true; });
  await ask();
  await dialog.getByRole('checkbox').check();
  await button(dialog, 'Allow').click();
  expect(await page.evaluate(() => window.response)).toEqual({ effect: 'allow', lifetime: 'session' });
  await expect(grants).toContainText('No grants yet.');
});

test('queued calls abort independently and destroy settles every remaining prompt', async ({ page, host }) => {
  const { dialog } = await direct(page, host);
  await page.evaluate(() => {
    const state = window.web;
    state.controllers = Array.from({ length: 65 }, () => new AbortController());
    // An earlier listener may consume the abort event. The presenter also
    // checks the signal when a queued request reaches the front.
    state.controllers[1].signal.addEventListener('abort', event => event.stopImmediatePropagation());
    state.queue = state.controllers.map(controller => state.ask(undefined, controller.signal));
  });
  await expect(dialog).toContainText('63 more waiting');
  const dismissed = { effect: 'cancel' };
  expect(await page.evaluate(() => window.web.queue[64])).toEqual(dismissed);
  await page.evaluate(() => {
    window.web.controllers[1].abort();
    window.web.controllers[2].abort();
  });
  await expect(dialog).toContainText('62 more waiting');
  expect(await page.evaluate(() => window.web.queue[2])).toEqual(dismissed);
  await page.evaluate(() => window.web.controllers[0].abort());
  expect(await page.evaluate(() => window.web.queue[1])).toEqual(dismissed);
  await expect(dialog).toContainText('60 more waiting');
  const all = await page.evaluate(async () => {
    window.ui.destroy();
    window.ui.destroy();
    window.ui.reportStorageError('save-failed');
    return Promise.all([...window.web.queue, window.web.ask()]);
  });
  expect(all).toEqual(Array(66).fill(dismissed));
  await expect(dialog).toHaveCount(0);
});

test('an unavailable native dialog cancels instead of accepting a request', async ({ page, host }) => {
  await direct(page, host);
  const outcome = await page.evaluate(() => {
    // The browser throws InvalidStateError for a detached dialog.
    document.querySelector('dialog').remove();
    return window.web.ask();
  });
  expect(outcome).toEqual({ effect: 'cancel' });
});

test('imported rule grants warn once and reset only records no longer allowed', async ({ page, host }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.type() === 'warning' && message.text().includes('DEFAULT_RULE_GRANTS')) warnings.push(message.text());
  });
  const { grants } = await direct(page, host, true);
  const first = network('https://api.example.test');
  const second = network('https://cdn.example.test', 'resource.bytes');
  await page.evaluate(({ first, second }) => {
    const { live, prompt } = window.web;
    const record = { principal: prompt.request.principal, effect: 'allow', lifetime: 'session' };
    live.grants = [
      { ...record, id: 'api', permission: first },
      { ...record, id: 'blocked', permission: second, effect: 'deny' },
      { ...record, id: 'dev', principal: { kind: 'development', target: 'local', artifactHash: record.principal.artifactHash },
        permission: { category: 'resource', domain: 'fs', operation: 'fs.list', scope: { kind: 'directory', value: '/' } } },
    ];
    window.ui.refresh();
  }, { first, second });
  await expect(grants.locator('.kehto-fw-mixed')).toHaveCount(1);
  await expect(grants).toContainText('Preview');
  expect(warnings).toEqual([]);
  await page.evaluate(() => {
    const { live, prompt, rules } = window.web;
    const [api, resource] = live.grants;
    rules.napplets[prompt.request.principal.manifestKey] = {
      domains: {}, operations: { 'resource.bytes': 'allow' },
    };
    live.grants.push({ ...api, id: 'rule:connect' }, { ...resource, effect: 'allow', id: 'rule:fetch' });
    window.ui.refresh();
    window.ui.refresh();
  });
  await expect(grants).toContainText('2 allowed by default rules');
  await expect.poll(() => warnings.length).toBe(1);
  expect(warnings[0]).toContain('PermissionAdapter.default_decision');
  expect(warnings[0]).toContain('once per approval UI');
  expect(warnings[0]).not.toContain('example.test');
  await page.getByLabel('Action for Everything else, all').selectOption('ask');
  await expect(grants).toContainText('1 allowed by default rules');
  expect(await page.evaluate(() => window.web.removed)).toEqual([{ id: 'rule:connect', durable: true, left: 4 }]);
  await button(grants, 'Reset default-rule grants for Notes').click();
  await expect(grants).not.toContainText('allowed by default rules');
  await button(grants, 'Revoke every grant for Notes').click();
  const removed = await page.evaluate(() => window.web.removed.slice(-2));
  expect(removed).toEqual([{ id: 'api', durable: true, left: 1 }, { id: 'blocked', durable: true, left: 1 }]);
  expect(warnings).toHaveLength(1);
});

test('Web grant failures report state, allow retry and disable controls during an outage', async ({ page, host }) => {
  const { grants } = await direct(page, host);
  const retry = button(grants, 'Retry permission storage');
  const alert = grants.getByRole('alert', { includeHidden: true });
  await page.evaluate(() => {
    const { live, prompt } = window.web;
    live.grants = [{ id: 'storage', principal: prompt.request.principal, permission: prompt.missing[0],
      lifetime: 'persistent', effect: 'allow' }];
    window.ui.reportStorageError('storage-unavailable');
    window.web.offline = true;
  });
  await expect(alert).toContainText('only session and once approvals');
  await button(grants, 'Clear all grants').click();
  await expect(alert).toContainText('save-failed');
  expect(await page.evaluate(() => window.web.removed)).toEqual([{ id: 'storage', durable: false, left: 0 }]);
  await retry.click();
  await expect(alert).toContainText('save-failed');
  await page.evaluate(() => { window.web.offline = false; });
  await retry.click();
  await expect(alert).toBeEmpty();
  await page.evaluate(() => {
    window.web.accessible = false;
    window.ui.refresh();
  });
  await expect(alert).toContainText('permission runtime is unavailable');
  await expect(retry).toBeHidden();
  await expect(button(grants, 'Clear all grants')).toBeDisabled();
});
