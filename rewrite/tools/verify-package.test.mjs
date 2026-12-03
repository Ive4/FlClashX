import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import {
  selectWindowsBuildTrace, verifyBuildTrace, verifyEmbeddedWintun, verifyWindowsMachine, verifyWindowsPayload,
  windowsTakeoverPayload,
} from './verify-package.mjs';

const binaries = ['flclash-tauri.exe', 'FlClashCore.exe'];
const digest = (content) => createHash('sha256').update(content).digest('hex');

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'flclash-package-test-'));
  t.after(() => rmSync(root, { recursive: true }));
  const hashes = {};
  for (const binary of binaries) {
    writeFileSync(join(root, binary), binary);
    hashes[binary] = digest(binary);
  }
  return { root, hashes };
}

test('requires the exact packaged host and single pinned Core', (t) => {
  const { root, hashes } = fixture(t);
  writeFileSync(join(root, 'uninstall.exe'), 'NSIS uninstaller');
  assert.deepEqual(verifyWindowsPayload(root, hashes), hashes);
  writeFileSync(join(root, 'FlClashCore.exe'), 'stale sidecar');
  assert.throws(() => verifyWindowsPayload(root, hashes), /binary_digest_mismatch/);
});

test('requires Windows payloads to match the requested processor architecture', () => {
  const x64 = 'x86_64-pc-windows-msvc';
  const arm64 = 'aarch64-pc-windows-msvc';
  const image = Buffer.alloc(0x46);
  image.writeUInt16LE(0x5a4d, 0);
  image.writeUInt32LE(0x40, 0x3c);
  image.writeUInt32LE(0x4550, 0x40);
  image.writeUInt16LE(0x8664, 0x44);
  verifyWindowsMachine(image, x64, 'FlClashCore.exe');
  assert.throws(() => verifyWindowsMachine(image, arm64, 'FlClashCore.exe'), /Expected PE image for aarch64.*FlClashCore/);
  image.writeUInt16LE(0xaa64, 0x44);
  verifyWindowsMachine(image, arm64, 'wintun.dll');
  assert.throws(() => verifyWindowsMachine(image, x64, 'wintun.dll'), /Expected PE image for x86_64.*wintun/);
  image.writeUInt32LE(0xffff, 0x3c);
  assert.throws(() => verifyWindowsMachine(image, arm64, 'wintun.dll'), /Expected PE image for aarch64.*wintun/);
});

test('the Windows takeover helper verifies the packaged host and Core names', (t) => {
  const { root, hashes } = fixture(t);
  const verified = verifyWindowsPayload(root, hashes);
  const helperIdentity = readFileSync(
    new URL('../crates/platform-windows/src/native/identity.rs', import.meta.url),
    'utf8',
  );
  const helperPayload = [...helperIdentity.matchAll(/^const (?:HOST_EXE|CORE_EXE): &str = "([^"]+)";/gm)]
    .map((match) => match[1]);
  assert.deepEqual(helperPayload.sort(), Object.keys(verified).sort());
});

test('rejects old cores, Go bindings and helpers from the package', (t) => {
  const { root, hashes } = fixture(t);
  for (const binary of ['FlClashCoreRust.exe', 'go_api.dll', 'FlClashHelperService.exe']) {
    const file = join(root, binary);
    writeFileSync(file, binary);
    assert.throws(() => verifyWindowsPayload(root, hashes), /unexpected_binary/);
    rmSync(file);
  }
});

test('a takeover installer requires the matching driver and helper beside the Core', (t) => {
  const { root, hashes } = fixture(t);
  const driver = Buffer.from('wintun-driver-image');
  const core = Buffer.concat([Buffer.from('Core PE'), driver]);
  writeFileSync(join(root, 'FlClashCore.exe'), core);
  hashes['FlClashCore.exe'] = digest(core);
  for (const [name, bytes] of [['wintun.dll', driver], ['flclash-helper.exe', Buffer.from('Helper PE')]]) {
    writeFileSync(join(root, name), bytes);
    hashes[name] = digest(bytes);
  }
  assert.deepEqual(verifyWindowsPayload(root, hashes, windowsTakeoverPayload), hashes);
  assert.throws(() => verifyWindowsPayload(root, hashes), /unexpected_binary/);
  assert.doesNotThrow(() => verifyEmbeddedWintun(core, driver));
  assert.throws(() => verifyEmbeddedWintun(core, Buffer.alloc(driver.length, 0)), /wintun_driver_mismatch/);
  rmSync(join(root, 'wintun.dll'));
  assert.throws(() => verifyWindowsPayload(root, hashes, windowsTakeoverPayload), /binary_missing: wintun.dll/);
});

test('rejects Go and gomobile in the process trace', () => {
  assert.doesNotThrow(() => verifyBuildTrace([
    { executable: 'C:\\toolchain\\cargo.exe', args: ['build', '--release', '--locked'] },
    { executable: '/usr/bin/node', args: ['scripts/stage-core.mjs'] },
  ]));
  for (const executable of ['go', 'C:\\Go\\bin\\GO.EXE', '/tmp/bin/gomobile']) {
    assert.throws(() => verifyBuildTrace([{ executable, args: ['build'] }]), /go_detected/);
  }
  assert.throws(() => verifyBuildTrace([]), /build_trace_missing/);
});

test('finds a grandchild delivered before its parents and excludes a reused parent PID', () => {
  const root = { executable: 'pwsh.exe', pid: 10, parentPid: 1, processSequence: '11', parentSequence: '1' };
  const child = { executable: 'cargo.exe', pid: 20, parentPid: 10, processSequence: '12', parentSequence: '11' };
  const grandchild = { executable: 'go.exe', pid: 30, parentPid: 20, processSequence: '13', parentSequence: '12' };
  const unrelated = { ...grandchild, processSequence: '23', parentSequence: '22' };
  const events = [grandchild, unrelated, child, root];
  const selected = selectWindowsBuildTrace(events, 10, 1);
  assert.deepEqual(selected.map((record) => record.processSequence), ['11', '12', '13']);
  assert.throws(() => verifyBuildTrace(selected), /go_detected/);
  assert.throws(() => selectWindowsBuildTrace(events, 11, 1), /root_missing_or_ambiguous/);
  assert.throws(() => selectWindowsBuildTrace([...events, { ...root, processSequence: '21' }], 10, 1), /root_missing_or_ambiguous/);
  assert.throws(() => selectWindowsBuildTrace([...events, child], 10, 1), /invalid_process_sequence/);
});
