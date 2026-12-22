import { expect, signedDocument, test } from '../lib/host.mjs';

// Match the defaults and shortcut grant in kehto/web's browser-approval-ui.test.ts.
// The editor is a trusted host control. No permission API enters the iframe.
const defaults = { version: 1, default: 'allow', domains: {}, operations: { 'link.open': 'ask' }, napplets: {} };

async function editor(page, host, options = {}) {
  const domains = ['keys', 'link', 'fs'];
  const signed = signedDocument({ kind: 15129, optional: domains });
  const mount = await host.open({ signed, domains });
  await mount.bound();
  const subject = 'nip5d:15129:' + signed.event.pubkey;
  const principal = { kind: 'verified', manifestKey: subject, artifactHash: signed.hash };
  await page.evaluate(async ({ defaults, options, principal }) => {
    const { createBrowserApprovalUi, BROWSER_APPROVAL_UI_STYLES } = await import('/approval.js');
    const style = document.createElement('style');
    style.textContent = BROWSER_APPROVAL_UI_STYLES;
    document.head.append(style);
    const grant = {
      id: 'keys-1', principal, effect: 'allow', lifetime: 'persistent',
      permission: {
        category: 'resource', domain: 'keys', operation: 'keys.registerAction',
        scope: { kind: 'exact', value: 'keys:chord:Escape' },
      },
    };
    const state = window.editor = {
      rules: structuredClone(defaults), saved: 0, tightened: 0, fail: false,
    };
    if (options.scoped) {
      state.rules.napplets[principal.manifestKey] = { default: 'ask', domains: {}, operations: {} };
      state.rules.napplets['development:offline'] = { domains: { link: 'deny' }, operations: {} };
    }
    const permissions = {
      available: true, grants: [grant], principals: [principal],
      rulesChanged() { state.tightened++; },
    };
    createBrowserApprovalUi({
      mount: document.querySelector('main'),
      labelForPrincipal: () => 'Trusted app',
      getPermissions: () => permissions,
      rules: {
        get: () => state.rules,
        set(next) {
          if (state.fail) throw new Error('No writable rule store');
          state.rules = next;
          state.saved++;
        },
        defaults: options.hideRestore ? undefined : () => defaults,
      },
    });
  }, { defaults, options, principal });

  const root = page.getByRole('region', { name: 'Default rules' });
  const scope = root.getByLabel('Rule applies to');
  const capability = root.getByLabel('Interface or operation');
  return {
    subject, root, scope, capability, mount,
    read: () => page.evaluate(() => window.editor),
    async add(target, action) {
      await capability.fill(target);
      await root.getByLabel('Rule action').selectOption(action);
      await root.getByRole('button', { name: 'Add rule' }).click();
    },
  };
}

test('permission editor separates global interface rules from a verified app’s operations', async ({ host, page }) => {
  const warnings = [];
  page.on('console', message => {
    if (message.text().includes('DEFAULT_RULE_GRANTS')) warnings.push(message.text());
  });
  const { root, scope, subject, capability, add, read, mount } = await editor(page, host);
  const frame = await mount.frame();
  expect(await frame.evaluate(() => ({
    domains: Object.keys(window.napplet).sort(),
    editor: typeof window.editor,
    approval: typeof window.connectBrowserApprovalUi,
  }))).toEqual({ domains: ['fs', 'keys', 'link'], editor: 'undefined', approval: 'undefined' });
  const fallback = root.getByLabel('Action for Everything else, all');
  await expect(fallback).toHaveValue('allow');
  await expect(root.getByLabel('Action for link.open, all')).toHaveValue('ask');
  await expect(root.getByRole('listitem').first().getByRole('button')).toHaveCount(0);
  await expect(scope.locator('option')).toHaveText(['All napplets', 'Trusted app']);
  expect(await root.locator('datalist option').evaluateAll(nodes => nodes.map(node => node.value)))
    .toEqual(['keys', 'keys.registerAction']);

  await add('fs', 'deny');
  expect((await read()).rules.domains).toEqual({ fs: 'deny' });
  await scope.selectOption(subject);
  await add(' keys.registerAction ', 'ask');
  await expect(capability).toHaveValue('');
  await expect(scope).toHaveValue(subject);
  expect((await read()).rules.napplets).toEqual({
    [subject]: { domains: {}, operations: { 'keys.registerAction': 'ask' } },
  });
  await root.getByLabel('Remove rule for fs.*, all').click();
  await root.getByLabel('Remove rule for keys.registerAction, Trusted app').click();
  expect((await read()).rules).toEqual(defaults);

  await fallback.selectOption('deny');
  expect((await read()).rules.default).toBe('deny');
  await root.getByLabel('Restore defaults').click();
  expect((await read()).rules).toEqual(defaults);
  expect(warnings).toEqual([]);
});

test('rule changes notify the runtime when they tighten access, including removal', async ({ host, page }) => {
  const { root, scope, subject, add, read } = await editor(page, host, { scoped: true });
  await root.getByLabel('Action for Everything, Trusted app').selectOption('allow');
  await scope.selectOption(subject);
  await add('link.open', 'allow');
  expect(await read()).toMatchObject({ saved: 2, tightened: 0 });
  await add('keys', 'ask');
  expect(await read()).toMatchObject({ saved: 3, tightened: 1 });
  await add('keys', 'allow');
  expect(await read()).toMatchObject({ saved: 4, tightened: 1 });

  await scope.selectOption('development:offline');
  await root.getByLabel('Remove rule for link.*, development:offline').click();
  await expect(scope).toHaveValue('');
  expect(await read()).toMatchObject({ saved: 5, tightened: 2 });
  expect(Object.keys((await read()).rules.napplets)).toEqual([subject]);
});

test('failed rule edits retain user input and leave previous permissions intact', async ({ host, page }) => {
  const { root, capability, add, read } = await editor(page, host, { hideRestore: true });
  const error = root.getByRole('alert', { includeHidden: true });
  await expect(root.getByLabel('Restore defaults')).toBeHidden();
  await add('Open Links!', 'allow');
  await expect(error).toHaveText('Enter an interface such as link, or an operation such as link.open.');
  await add('a'.repeat(257), 'allow');
  await expect(error).toHaveText('That rule could not be saved.');
  await page.evaluate(() => { window.editor.fail = true; });
  await add('link.open', 'deny');
  await expect(error).toHaveText('That rule could not be saved.');
  await expect(capability).toHaveValue('link.open');
  expect(await read()).toMatchObject({ rules: defaults, saved: 0, tightened: 0 });
  await page.evaluate(() => { window.editor.fail = false; });
  await capability.press('Enter');
  await expect(error).toBeEmpty();
  await expect(error).toBeHidden();
  await expect(capability).toHaveValue('');
  expect(await read()).toMatchObject({
    rules: { operations: { 'link.open': 'deny' } }, saved: 1, tightened: 1,
  });
});
