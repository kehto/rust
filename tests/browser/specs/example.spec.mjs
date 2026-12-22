import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { expect, test as base } from '../lib/host.mjs';

const test = base.extend({
  desk: async ({ page, exampleBinary }, use) => {
    const server = spawn(exampleBinary, ['--port', '0'], { stdio: ['ignore', 'pipe', 'inherit'] });
    const exited = once(server, 'exit');
    try {
      const lines = createInterface({ input: server.stdout });
      const [url] = await Promise.race([
        once(lines, 'line'),
        exited.then(() => { throw new Error('Example exited before printing a URL'); }),
      ]);
      const unexpected = [];
      page.on('pageerror', error => unexpected.push(error.message));
      page.on('console', message => {
        if (message.type() === 'error') unexpected.push(message.text());
      });
      const frame = page.frameLocator('iframe');
      async function open() {
        await page.goto(url);
        await expect(page.locator('#status')).toHaveText('Connected');
        await expect(page).toHaveURL(new URL('/', url).href);
        await expect(page.locator('iframe')).toHaveCount(1);
        await expect(page.locator('iframe')).toHaveAttribute('sandbox', 'allow-scripts');
        await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
      }
      await use({ open, frame, exited, origin: new URL(url).origin });
      expect(unexpected).toEqual([]);
    } finally {
      if (server.exitCode === null && server.signalCode === null) server.kill();
      await exited;
    }
  },
});

async function remount(page, selector) {
  const current = await page.locator('iframe').elementHandle();
  const previous = await current.contentFrame();
  const detached = page.waitForEvent('framedetached', { predicate: f => f === previous });
  await page.locator(selector).click();
  await detached;
  expect(await current.evaluate(element => element.isConnected)).toBe(false);
  await expect(page.locator('#status')).toHaveText('Connected');
}

test('the example preserves shared state across reloads while host controls remain live', async ({ page, desk }) => {
  await desk.open();
  const { frame } = desk;
  const water = frame.getByRole('checkbox', { name: 'Water bottle' });
  await water.check();
  await expect(frame.locator('#progress')).toHaveText('1 of 5 packed');
  await expect(frame.locator('#save-state')).toHaveText('Saved');
  await page.reload();
  await expect(water).toBeChecked();
  await page.locator('#clay').click();
  await expect(frame.locator('html')).toHaveAttribute('data-theme', 'Clay');
  await remount(page, '#reload');
  await expect(water).toBeChecked();
  await remount(page, '#storage');
  await expect(water).not.toBeChecked();
  await expect(frame.locator('#save-state')).toHaveText('This window only');
  await page.reload();
  await expect(page.locator('#storage')).not.toBeChecked();
  await expect(frame.locator('html')).toHaveAttribute('data-theme', 'Clay');
  await expect(frame.locator('#save-state')).toHaveText('This window only');
  await expect(water).not.toBeChecked();
  await remount(page, '#storage');
  await expect(water).toBeChecked();
  await page.locator('#toggle').click();
  await expect(page.locator('iframe')).toHaveCount(0);
  await page.locator('#open').click();
  await expect(water).toBeChecked();
  await page.locator('#stop').click();
  await page.locator('#quit').click();
  await expect(page.locator('#status')).toHaveText('Stopped');
  await expect(page.locator('iframe')).toHaveCount(0);
  expect(await desk.exited).toEqual([0, null]);
});

test('the sandbox accepts keyboard and button edits as text and resets the list', async ({ desk }) => {
  await desk.open();
  const { frame } = desk;
  const custom = frame.getByRole('textbox', { name: 'New item' });
  await custom.fill('Headlamp');
  await custom.press('Enter');
  await expect(frame.getByRole('checkbox', { name: 'Headlamp' })).toBeVisible();
  await expect(frame.locator('#progress')).toHaveText('0 of 6 packed');
  await frame.getByRole('button', { name: 'Remove Headlamp' }).click();
  await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
  const label = '<em>Hat</em>';
  await custom.fill(label);
  await frame.getByRole('button', { name: '+ Add' }).click();
  await frame.getByRole('checkbox', { name: label }).check();
  await expect(frame.locator('em')).toHaveCount(0);
  await expect(frame.locator('#progress')).toHaveText('1 of 6 packed');
  await expect(frame.locator('#save-state')).toHaveText('Saved');
  await frame.getByRole('button', { name: 'Reset list' }).click();
  await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
  await expect(frame.locator('#save-state')).toHaveText('Saved');
  await expect(frame.getByRole('checkbox', { name: label })).toHaveCount(0);
});

test('the verified event describes the original bytes and host controls keep the frame live', async ({ page, desk }) => {
  await desk.open();
  const applet = new URL('../../../examples/host-shell/applet/', import.meta.url);
  const bytes = readFileSync(new URL('index.html', applet));
  const manifest = JSON.parse(readFileSync(new URL('manifest.json', applet), 'utf8'));
  await page.locator('#verify').click();
  await expect(page.locator('#manifest')).toBeVisible();
  await expect(page.locator('#digest')).toHaveText(createHash('sha256').update(bytes).digest('hex'));
  expect(JSON.parse(await page.locator('#event').textContent())).toEqual(manifest);
  await page.locator('#done').click();
  await page.locator('#stop').click();
  await page.locator('#cancel').click();
  await expect(page.locator('#status')).toHaveText('Connected');
  await page.locator('#ink').click();
  await expect(desk.frame.locator('html')).toHaveAttribute('data-theme', 'Ink');
  await expect(page.locator('#log li').first()).toContainText('theme.changed');
  await page.locator('#clear').click();
  await expect(page.locator('#log li')).toHaveCount(0);
  await expect(page.locator('#quiet')).toBeVisible();
  await expect(page.locator('#clear')).toBeDisabled();
});

test('a bare loopback URL never requests an applet without the launch key', async ({ page, desk }) => {
  const calls = [];
  page.on('request', request => {
    if (new URL(request.url()).pathname === '/call') calls.push(request.method());
  });
  await page.goto(desk.origin);
  await expect(page.locator('#status')).toHaveText('Disconnected');
  await expect(page.locator('#detail')).toContainText('full URL');
  await expect(page.locator('#open')).toBeHidden();
  await expect(page.locator('iframe')).toHaveCount(0);
  expect(calls).toEqual([]);
});

test('pasting the complete URL into a disconnected tab consumes its fragment', async ({ page, desk }) => {
  await page.goto(desk.origin);
  await expect(page.locator('#status')).toHaveText('Disconnected');
  await desk.open();
  const active = await page.locator('iframe').elementHandle();
  await page.goto(desk.origin + '/#another-fragment');
  await expect(page).toHaveURL(desk.origin + '/');
  expect(await active.evaluate(element => element.isConnected)).toBe(true);
  await page.locator('#clay').click();
  await expect(desk.frame.locator('html')).toHaveAttribute('data-theme', 'Clay');
});

test('a malformed stored list can be replaced without ever rendering it', async ({ page, desk }) => {
  await desk.open();
  const { frame } = desk;
  await frame.locator('html').evaluate(() =>
    window.napplet.storage.setItem('trail-kit', JSON.stringify([{ name: 'Broken', packed: 'yes' }])));
  await remount(page, '#reload');
  await expect(frame.locator('#save-state')).toHaveText('Could not load list');
  await expect(frame.getByText('Broken')).toHaveCount(0);
  await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
  await frame.getByRole('button', { name: 'Reset list' }).click();
  await expect(frame.locator('#save-state')).toHaveText('Saved');
  await remount(page, '#reload');
  await expect(frame.locator('#save-state')).toHaveText('Saved');
});

test('one denied write is visible and the next edit reaches Rust', async ({ page, desk }) => {
  await desk.open();
  // Inject the draft NAP-STORAGE quota error for just one write. All other
  // messages still pass through the signed document's private channel.
  let refused = false;
  await page.route('**/call', route => {
    const { op, message } = route.request().postDataJSON();
    if (refused || op !== 'message' || message.type !== 'storage.set') return route.continue();
    refused = true;
    return route.fulfill({ json: [{ type: 'storage.set.result', id: message.id, error: 'quota exceeded' }] });
  });
  const { frame } = desk;
  const water = frame.getByRole('checkbox', { name: 'Water bottle' });
  await water.check();
  await expect(frame.locator('#save-state')).toHaveText('Save failed');
  await frame.getByRole('checkbox', { name: 'Trail map' }).check();
  await expect(frame.locator('#save-state')).toHaveText('Saved');
  await remount(page, '#reload');
  await expect(frame.locator('#progress')).toHaveText('2 of 5 packed');
  await expect(water).toBeChecked();
});
