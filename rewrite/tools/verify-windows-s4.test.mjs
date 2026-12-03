import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const sha = 'a'.repeat(64);
const verifier = fileURLToPath(new URL('./verify-windows-s4.mjs', import.meta.url));
const passing = {
  installerSha256: sha,
  windowsBuild: '10.0.26100',
  exactInstalledPayload: true,
  requestedS4: true,
  emulatorDiskSuspend: true,
  firstEmulatorPid: 101,
  secondEmulatorPid: 102,
  sleepEvents: [{ phase: 1, event: 'SUSPEND_DISK' }],
  windowsResume: { TargetState: '5', EffectiveState: '5', WakeFromState: '5' },
  windowsHibernate: [{ TargetState: '5', EffectiveState: '5', HiberReadDuration: '2545' }],
  sameProbeAfterPowerCycle: true,
  sameAppAfterWake: true,
  beforeHttp: 200,
  afterHttp: 200,
  beforeCore: [201],
  afterCore: [202],
  explicitProxyBeforeAndAfter: true,
  upstreamMatchesBeforeAndAfter: true,
  normalAppExit: true,
  networkRestored: true,
  errors: null,
};

function run(t, files, expectedSha = sha) {
  const directory = mkdtempSync(join(tmpdir(), 'flclash-s4-receipts-'));
  t.after(() => rmSync(directory, { recursive: true }));
  const paths = files.map((contents, index) => {
    const path = join(directory, 'receipt-' + index + '.json');
    writeFileSync(path, typeof contents === 'string' ? contents : JSON.stringify(contents));
    return path;
  });
  const { status, stdout, stderr } = spawnSync(process.execPath, [verifier, expectedSha, ...paths], { encoding: 'utf8' });
  return { status, stdout, stderr };
}

test('accepts a complete exact-package S4 receipt', (t) => {
  const result = run(t, [passing]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^PASS .*receipt-0\.json/m);
});

test('reports a broken wake and still checks the rest of the batch', (t) => {
  const result = run(t, [{ ...passing, afterHttp: null, afterCore: null, errors: 'probe deadline' }, passing]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /^FAIL .*receipt-0\.json:.*forwarding/m);
  assert.match(result.stdout, /^PASS .*receipt-1\.json/m);
});

test('never counts hybrid S3 or a mismatched package as S4 acceptance', (t) => {
  const result = run(t, [
    { ...passing, windowsResume: { ...passing.windowsResume, WakeFromState: '4' } },
    { ...passing, installerSha256: 'b'.repeat(64) },
  ]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /^FAIL .*receipt-0\.json:.*native-s4/m);
  assert.match(result.stdout, /^FAIL .*receipt-1\.json:.*package/m);
});

test('requires one Core on each side, upstream proof and clean exit', (t) => {
  const result = run(t, [{ ...passing, afterCore: [201, 202], upstreamMatchesBeforeAndAfter: false, networkRestored: null }]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /^FAIL .*:.*core-ownership.*forwarding.*cleanup/m);
});

test('handles a malformed receipt and rejects an invalid expected hash', (t) => {
  const result = run(t, ['not json', passing]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /^FAIL .*receipt-0\.json:.*receipt/m);
  assert.match(result.stdout, /^PASS .*receipt-1\.json/m);
  const badHash = run(t, [passing], 'bad');
  assert.equal(badHash.status, 2, badHash.stderr);
  assert.match(badHash.stderr, /SHA-256/);
});
