import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { expect, test } from '../lib/host.mjs';

test('the example preserves shared state across reloads while host controls remain live', async ({ page, exampleBinary }) => {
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
    await page.goto(url);
    const frame = page.frameLocator('iframe');
    const water = frame.getByRole('checkbox', { name: 'Water bottle' });
    await expect(page.locator('#status')).toHaveText('Connected');
    await expect(page).toHaveURL(new URL('/', url).href);
    await expect(page.locator('iframe')).toHaveCount(1);
    await expect(page.locator('iframe')).toHaveAttribute('sandbox', 'allow-scripts');
    await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
    const custom = frame.getByRole('textbox', { name: 'New item' });
    await custom.fill('Headlamp');
    await custom.press('Enter');
    await expect(frame.getByRole('checkbox', { name: 'Headlamp' })).toBeVisible();
    await expect(frame.locator('#progress')).toHaveText('0 of 6 packed');
    await frame.getByRole('button', { name: 'Remove Headlamp' }).click();
    await expect(frame.locator('#progress')).toHaveText('0 of 5 packed');
    await water.check();
    await expect(frame.locator('#progress')).toHaveText('1 of 5 packed');
    await expect(frame.locator('#save-state')).toHaveText('Saved');
    await page.reload();
    await expect(water).toBeChecked();
    await page.locator('#clay').click();
    await expect(frame.locator('html')).toHaveAttribute('data-theme', 'Clay');

    async function remount(selector) {
      const current = await page.locator('iframe').elementHandle();
      const previous = await current.contentFrame();
      const detached = page.waitForEvent('framedetached', { predicate: f => f === previous });
      await page.locator(selector).click();
      await detached;
      expect(await current.evaluate(element => element.isConnected)).toBe(false);
      await expect(page.locator('#status')).toHaveText('Connected');
    }
    await remount('#reload');
    await expect(water).toBeChecked();
    await remount('#storage');
    await expect(water).not.toBeChecked();
    await expect(frame.locator('#save-state')).toHaveText('This window only');
    await page.reload();
    await expect(page.locator('#storage')).not.toBeChecked();
    await expect(frame.locator('html')).toHaveAttribute('data-theme', 'Clay');
    await expect(frame.locator('#save-state')).toHaveText('This window only');
    await expect(water).not.toBeChecked();
    await remount('#storage');
    await expect(water).toBeChecked();
    await page.locator('#toggle').click();
    await expect(page.locator('iframe')).toHaveCount(0);
    await page.locator('#open').click();
    await expect(water).toBeChecked();
    await page.locator('#stop').click();
    await page.locator('#quit').click();
    await expect(page.locator('#status')).toHaveText('Stopped');
    await expect(page.locator('iframe')).toHaveCount(0);
    expect(await exited).toEqual([0, null]);
    expect(unexpected).toEqual([]);
  } finally {
    if (server.exitCode === null && server.signalCode === null) server.kill();
    await exited;
  }
});
