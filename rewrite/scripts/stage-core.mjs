import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const core = fileURLToPath(new URL('../../core/rust/', import.meta.url));
const binaries = fileURLToPath(new URL('../src-tauri/binaries/', import.meta.url));
const rustHost = execFileSync('rustc', ['-vV'], { cwd: core, encoding: 'utf8' })
  .match(/^host: (\S+)$/m)?.[1];
const target = process.env.TAURI_ENV_TARGET_TRIPLE ?? process.env.CARGO_BUILD_TARGET ?? rustHost;
if (!target || !/^[\w-]+$/.test(target)) throw new Error('Expected a Rust target triple');

const buildEnv = { ...process.env };
if (target.endsWith('-pc-windows-msvc')) {
  // BoringSSL follows Rust's CRT setting. The sidecar must run on a clean Windows install.
  if (buildEnv.CARGO_ENCODED_RUSTFLAGS !== undefined) {
    buildEnv.CARGO_ENCODED_RUSTFLAGS = [buildEnv.CARGO_ENCODED_RUSTFLAGS, '-C', 'target-feature=+crt-static']
      .filter(Boolean).join('\x1f');
  } else {
    buildEnv.RUSTFLAGS = [buildEnv.RUSTFLAGS, '-C target-feature=+crt-static'].filter(Boolean).join(' ');
  }
}

const metadata = JSON.parse(execFileSync(
  'cargo', ['metadata', '--format-version', '1', '--no-deps', '--locked'],
  { cwd: core, encoding: 'utf8' },
));
execFileSync('cargo', [
  'build', '--locked', '--release', '--bin', 'FlClashCore', '--target', target,
], { cwd: core, env: buildEnv, stdio: 'inherit' });

const extension = target.includes('-windows-') ? '.exe' : '';
mkdirSync(binaries, { recursive: true });
copyFileSync(
  join(metadata.target_directory, target, 'release', `FlClashCore${extension}`),
  join(binaries, `FlClashCore-${target}${extension}`),
);
