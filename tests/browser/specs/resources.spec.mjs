import { expect, test } from '../lib/host.mjs';

const dataUrl = 'data:application/octet-stream;base64,AAEC/w==';

test('resource data decodes to bytes, keeps bulk failures local, and revokes object URLs', async ({ host }) => {
  const mount = await host.open({ domains: ['resource'] });
  const frame = await mount.frame();
  const result = await frame.evaluate(async url => {
    const { resource } = window.napplet;
    const info = await resource.info();
    const bytes = async blob => [...new Uint8Array(await blob.arrayBuffer())];
    const blob = await resource.bytes(url);
    const [first, second] = await resource.bytesMany([url, 'file:///example']);
    const failure = await resource.bytes('file:///example').catch(error => error.message);
    window.handle = resource.bytesAsObjectURL(url);
    return { schemes: info.schemes, bytes: await bytes(blob), mime: blob.type, bulk: await bytes(first.blob), second, failure };
  }, dataUrl);
  expect(result.schemes).toContainEqual({ enabled: true, scheme: 'data' });
  expect(result.bytes).toEqual([0, 1, 2, 255]);
  expect(result.mime).toBe('application/octet-stream');
  expect(result.bulk).toEqual(result.bytes);
  expect(result.second).toMatchObject({ ok: false, error: 'unsupported-scheme' });
  expect(result.failure).toBe('unsupported-scheme');
  await frame.waitForFunction(() => window.handle.url.startsWith('blob:'));
  expect(await frame.evaluate(() => {
    window.handle.revoke();
    window.handle.revoke();
    window.napplet.resource.revokeAllObjectURLs();
    return window.handle.url;
  })).toBe('');
});

test('resource cancellation preserves request IDs and noncanonical byte results reject', async ({ host }) => {
  const mount = await host.open({ domains: ['resource'], manual: true });
  const frame = await mount.frame();
  const aborted = await frame.evaluate(async url => {
    const { resource } = window.napplet;
    const stop = new AbortController();
    const signal = stop.signal;
    const first = resource.bytes(url, { signal }).catch(error => error.name);
    stop.abort();
    const second = resource.bytesMany([url], { signal }).catch(error => error.name);
    window.pending = Promise.all(['missing', 'invalid', 'padding'].map(() =>
      resource.bytes(url).catch(error => error.message)));
    return Promise.all([first, second]);
  }, dataUrl);
  expect(aborted).toEqual(['AbortError', 'AbortError']);
  await expect.poll(async () => (await mount.inspect()).messages.length).toBe(5);
  const [request, cancellation, ...reads] = (await mount.inspect()).messages;
  expect(cancellation).toEqual({ type: 'resource.cancel', id: request.id });
  const invalid = [[0], 'A===', 'AB=='];
  for (const [index, read] of [...reads].reverse().entries()) {
    await mount.send({ type: 'resource.bytes.result', id: read.id, blob: invalid[index], mime: 'text/plain' });
  }
  expect(await frame.evaluate(() => window.pending)).toEqual(Array(3).fill('resource result has non-canonical base64'));
});

test('the mock filesystem exposes bounded reads and rejects unknown paths', async ({ host }) => {
  const frame = await (await host.open({ domains: ['fs'] })).frame();
  const result = await frame.evaluate(async () => {
    const { fs } = window.napplet;
    const path = '/downloads/iso/SHA256SUMS';
    const [info, stat, entries, read, missing] = await Promise.all([
      fs.info(), fs.stat(path), fs.list('/downloads'), fs.read(path, { offset: 0, length: 8 }),
      fs.read('/downloads/absent').catch(error => error.message),
    ]);
    return { info, stat, entries, read, text: atob(read.data), missing };
  });
  expect(result.info.limits.maxReadBytes).toBeGreaterThan(8);
  expect(result.entries).toContainEqual(expect.objectContaining({ kind: 'directory', name: 'iso' }));
  expect(result.stat).toMatchObject({ kind: 'file', path: '/downloads/iso/SHA256SUMS' });
  expect(result.read).toMatchObject({ bytesRead: 8, offset: 0, eof: false, size: result.stat.size });
  expect(result.text).toMatch(/^[a-f0-9]{8}$/);
  expect(result.missing).toBe('not-found');
});

test('mock filesystem pickers, writes and watches stay in the virtual downloads root', async ({ host }) => {
  const frame = await (await host.open({ domains: ['fs'] })).frame();
  const result = await frame.evaluate(async () => {
    const { fs } = window.napplet;
    const picks = await Promise.all([fs.pickFile(), fs.pickFiles(), fs.pickDirectory(), fs.pickSaveFile()]);
    const dir = '/downloads/example';
    await fs.mkdir(dir);
    const watchId = await fs.watch(dir, { recursive: true });
    const changes = [];
    const events = fs.onChanged(change => changes.push(change));
    const created = await fs.write(dir + '/entry', 'AAEC/w==');
    await fs.move(dir + '/entry', dir + '/renamed');
    const read = await fs.read(dir + '/renamed');
    await fs.unwatch(watchId);
    events.close();
    await fs.remove(dir, true);
    return { picks: picks.map(pick => pick.entries[0].kind), watchId, changes, created, read };
  });
  expect(result.picks).toEqual(['file', 'file', 'directory', 'file']);
  expect(result.created.bytesWritten).toBe(4);
  expect(result.read).toMatchObject({ bytesRead: 4, data: 'AAEC/w==' });
  expect(result.changes).toEqual([
    { watchId: result.watchId, kind: 'created', path: '/downloads/example/entry' },
    { watchId: result.watchId, kind: 'moved', fromPath: '/downloads/example/entry', path: '/downloads/example/renamed' },
  ]);
});
