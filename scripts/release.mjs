// Plan uploads without reading credentials. Only the release workflow uploads.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

export function releaseCrates(metadata, requestedVersion) {
  const { packages, workspace_root: root } = metadata;
  const crates = packages.filter((pkg) => pkg.publish === null || pkg.publish.length > 0);
  if (!crates.length) throw new Error('No publishable crates in this workspace');
  const version = requestedVersion ?? crates[0].version;
  for (const pkg of crates) {
    const dir = pkg.name.slice('kehto-'.length);
    if (!/^kehto-[a-z0-9-]+$/.test(pkg.name) ||
        pkg.manifest_path !== join(root, 'crates', dir, 'Cargo.toml') ||
        (pkg.publish && !pkg.publish.includes('crates-io'))) {
      throw new Error(`Unexpected public package ${pkg.name} at ${pkg.manifest_path}`);
    }
    if (pkg.version !== version) {
      throw new Error(`${pkg.name} is ${pkg.version}, expected ${version}`);
    }
  }
  return crates;
}

export async function publishedVersions(name, request = fetch) {
  // All package names in this workspace start with "keht".
  const response = await request(`https://index.crates.io/ke/ht/${name}`, {
    headers: { 'User-Agent': 'kehto-rust-release (https://github.com/kehto/rust)' },
    signal: AbortSignal.timeout(15_000),
  });
  if (response.status === 404) return [];
  if (!response.ok) throw new Error(`Registry lookup failed for ${name} (HTTP ${response.status})`);
  const rows = (await response.text()).trim().split('\n').map((line) => JSON.parse(line));
  for (const row of rows) {
    if (row.name !== name || !row.vers || !/^[0-9a-f]{64}$/.test(row.cksum) ||
        typeof row.yanked !== 'boolean') {
      throw new Error(`Invalid registry record for ${name}`);
    }
  }
  return rows;
}

export async function pendingUploads(crates, mode, readIndex, checksum) {
  if (mode !== 'bootstrap' && mode !== 'trusted') throw new Error('Choose a publish mode');
  const pending = [];
  for (const { name, version } of crates) {
    const versions = await readIndex(name);
    const existing = versions.find((row) => row.vers === version);
    if (existing) {
      if (existing.yanked || existing.cksum !== checksum(name, version)) {
        throw new Error(`Refusing to reuse a yanked or different archive for ${name} ${version}`);
      }
      continue;
    }
    if (mode === 'trusted' && !versions.length) {
      throw new Error(`${name} needs an initial publish with an API token`);
    }
    if (mode === 'bootstrap' && versions.length) {
      throw new Error(`${name} already exists. Use trusted publishing for new versions`);
    }
    pending.push(name);
  }
  return pending;
}

async function main([command, version, mode]) {
  const metadata = JSON.parse(execFileSync('cargo', [
    'metadata', '--format-version', '1', '--no-deps', '--locked',
  ], { encoding: 'utf8' }));
  const crates = releaseCrates(metadata, version);
  console.log(`Validated ${crates.length} crates for ${crates[0].version}`);
  if (command === 'check') return;
  if (command !== 'plan' || !version || !['bootstrap', 'trusted'].includes(mode)) {
    throw new Error('Expected check [VERSION] or plan VERSION bootstrap|trusted');
  }

  // Rebuild every archive together, even when resuming a partial upload.
  execFileSync('cargo', [
    'package', '--locked', '--registry', 'crates-io',
    ...crates.flatMap(({ name }) => ['--package', name]),
  ], { stdio: 'inherit' });
  const pending = await pendingUploads(crates, mode, publishedVersions, (name, release) => {
    const path = join(metadata.target_directory, 'package', `${name}-${release}.crate`);
    return createHash('sha256').update(readFileSync(path)).digest('hex');
  });
  console.log(`Pending uploads: ${pending.join(' ') || 'none'}`);
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, `packages=${pending.join(' ')}\n`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2));
}
