import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { selectWindowsBuildTrace, verifyBuildTrace, verifyWindowsPayload } from './verify-package.mjs';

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

test('rejects old cores, Go bindings and helpers from the package', (t) => {
  const { root, hashes } = fixture(t);
  for (const binary of ['FlClashCoreRust.exe', 'go_api.dll', 'FlClashHelperService.exe']) {
    const file = join(root, binary);
    writeFileSync(file, binary);
    assert.throws(() => verifyWindowsPayload(root, hashes), /unexpected_binary/);
    rmSync(file);
  }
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
