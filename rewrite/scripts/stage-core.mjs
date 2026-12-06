import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';

const architecture = { x64: 'x86_64', arm64: 'aarch64' }[process.arch];
const platform = {
  win32: 'pc-windows-msvc',
  darwin: 'apple-darwin',
  linux: 'unknown-linux-gnu',
}[process.platform];
const target = process.env.TAURI_ENV_TARGET_TRIPLE ?? process.env.CARGO_BUILD_TARGET ??
  (architecture && platform && `${architecture}-${platform}`);
const release = JSON.parse(readFileSync(new URL('../../core/meow-release.json', import.meta.url), 'utf8'));
const asset = `FlClashCore-${target}${target?.includes('-windows-') ? '.exe' : ''}`;
const expected = release.sha256[asset];
if (!/^v\d+\.\d+\.\d+-f\.\d+$/.test(release.tag) || !/^[0-9a-f]{64}$/.test(expected ?? '')) {
  throw new Error(`Invalid Rust Core release pin for ${asset}`);
}
const binaries = new URL('../src-tauri/binaries/', import.meta.url);
const destination = new URL(asset, binaries);
const hash = (data) => createHash('sha256').update(data).digest('hex');
if (!existsSync(destination) || hash(readFileSync(destination)) !== expected) {
  const url = `https://github.com/Ive4/meow-rs/releases/download/${release.tag}/${asset}`;
  const response = await fetch(url, { signal: AbortSignal.timeout(120_000) });
  if (!response.ok) throw new Error(`Downloading ${asset} from ${release.tag} returned HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  if (hash(bytes) !== expected) throw new Error(`SHA-256 mismatch for ${asset} from ${release.tag}`);
  mkdirSync(binaries, { recursive: true });
  const partial = new URL(`${asset}.${process.pid}.download`, binaries);
  try {
    writeFileSync(partial, bytes, { mode: 0o755 });
    renameSync(partial, destination);
  } finally {
    rmSync(partial, { force: true });
  }
}
