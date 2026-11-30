import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { verifyEvidence } from './verify-evidence.mjs';

const legacyCommit = '1f808e07816c6f2a0a3267170bdb484a9d25f3ea';
const legacyGitlink = '85f7521025906584e60bbfefa1317787457f48ed';
const fixtureSha256 = 'a'.repeat(64);
const host = { platform: 'windows', arch: 'x64', version: '10.0.19045' };
const webview = { engine: 'webview2', version: '134.0.3124.95' };

function sampleAcceptance() {
  return {
    legacyFixtures: {
      legacyCommit,
      legacyGitlink,
      rustReference: { rewriteForkCommit: 'c'.repeat(40) },
      fixtures: [
        {
          id: 'fusion-source',
          kind: 'baseline-source',
          path: 'core/profile_fusion_test.go',
          sha256: fixtureSha256,
        },
      ],
    },
    compatibility: [
      {
        id: 'profile-fusion',
        platform: 'portable',
        featureIds: ['F16'],
        fixtureSha256,
        expected: { runningSources: ['a'] },
        observed: { runningSources: ['a'] },
        status: 'passed',
        evidence: [
          {
            level: 'executed-baseline',
            legacyCommit,
            legacyGitlink,
            fixtureSha256,
            host,
            command: 'archived baseline test invocation',
            exitCode: 0,
            record: 'rewrite/acceptance/runs/fusion-run.json',
            recordSha256: 'f'.repeat(64),
          },
        ],
      },
    ],
    platforms: [
      {
        ...host,
        webview,
        packageKind: 'exe',
        verification: {
          status: 'passed',
          evidence: [
            {
              ...host,
              webview,
              packageKind: 'exe',
              level: 'real-signed-install',
              appCommit: 'b'.repeat(40),
              forkCommit: 'c'.repeat(40),
              artifactSha256: 'd'.repeat(64),
              record: 'rewrite/acceptance/runs/windows-candidate.json',
              recordSha256: 'f'.repeat(64),
              checks: { signedInstall: true, css: true, input: true, bottomNavCssPx: 56 },
            },
          ],
        },
      },
    ],
  };
}

test('accepts a matching baseline execution and signed install record', () => {
  assert.doesNotThrow(() => verifyEvidence(sampleAcceptance()));
});

test('acceptanceRequiresEvidence rejects a pass without archived proof', () => {
  const missingProof = sampleAcceptance();
  missingProof.compatibility[0].evidence = [];
  assert.throws(() => verifyEvidence(missingProof), /evidence_required/);
});

test('source inspection, a fake, and loopback cannot pass for baseline execution', () => {
  for (const level of ['source-inspection', 'fake', 'loopback']) {
    const acceptance = sampleAcceptance();
    acceptance.compatibility[0].evidence[0].level = level;
    assert.throws(() => verifyEvidence(acceptance), /evidence_required/, level);
  }
});

test('a failing baseline command cannot produce a passing row', () => {
  const acceptance = sampleAcceptance();
  acceptance.compatibility[0].evidence[0].exitCode = 1;
  assert.throws(() => verifyEvidence(acceptance), /evidence_required/);
});

test('a passing row must match its expected behavior and a registered fixture digest', () => {
  const mismatch = sampleAcceptance();
  mismatch.compatibility[0].observed = { runningSources: ['b'] };
  assert.throws(() => verifyEvidence(mismatch), /observation_mismatch/);

  const unknownFixture = sampleAcceptance();
  unknownFixture.compatibility[0].fixtureSha256 = 'e'.repeat(64);
  assert.throws(() => verifyEvidence(unknownFixture), /fixture_sha256_mismatch/);
});

test('a baseline proof cannot be reused for a different platform or fixture', () => {
  const wrongPlatform = sampleAcceptance();
  wrongPlatform.compatibility[0].platform = 'macos';
  assert.throws(() => verifyEvidence(wrongPlatform), /baseline_evidence_mismatch/);

  const wrongFixture = sampleAcceptance();
  wrongFixture.compatibility[0].evidence[0].fixtureSha256 = 'e'.repeat(64);
  assert.throws(() => verifyEvidence(wrongFixture), /fixture_sha256_mismatch/);
});

test('idsBindToExactLegacyCommit rejects a different gitlink or app commit', () => {
  const wrongGitlink = sampleAcceptance();
  wrongGitlink.legacyFixtures.legacyGitlink = '1da5ead140e8aaddee50b464c3ee2b09d3e5b829';
  assert.throws(() => verifyEvidence(wrongGitlink), /legacy_gitlink_mismatch/);

  const wrongCommit = sampleAcceptance();
  wrongCommit.legacyFixtures.legacyCommit = 'b'.repeat(40);
  assert.throws(() => verifyEvidence(wrongCommit), /legacy_commit_mismatch/);

  const wrongRun = sampleAcceptance();
  wrongRun.compatibility[0].evidence[0].legacyCommit = 'b'.repeat(40);
  assert.throws(() => verifyEvidence(wrongRun), /legacy_commit_mismatch/);
});

test('a local WebView observation cannot stand for a signed install', () => {
  const acceptance = sampleAcceptance();
  acceptance.platforms[0].verification.evidence[0].level = 'local-environment';
  assert.throws(() => verifyEvidence(acceptance), /evidence_required/);
});

test('signed evidence only covers its measured OS, architecture, engine, and package', () => {
  for (const [field, value] of Object.entries({
    platform: 'macos',
    arch: 'arm64',
    version: '10.0.26100',
    webview: { ...webview, version: '135.0.3179.54' },
    packageKind: 'zip',
  })) {
    const acceptance = sampleAcceptance();
    acceptance.platforms[0][field] = value;
    assert.throws(() => verifyEvidence(acceptance), /platform_evidence_mismatch/, field);
  }
});

test('a signed install needs candidate versions and actual UI checks', () => {
  const missingVersion = sampleAcceptance();
  missingVersion.platforms[0].version = null;
  assert.throws(() => verifyEvidence(missingVersion), /evidence_required/);

  const missingMeasurement = sampleAcceptance();
  delete missingMeasurement.platforms[0].verification.evidence[0].checks.bottomNavCssPx;
  assert.throws(() => verifyEvidence(missingMeasurement), /evidence_required/);
});

test('a signed candidate must use the pinned rewrite fork', () => {
  const acceptance = sampleAcceptance();
  acceptance.platforms[0].verification.evidence[0].forkCommit = 'e'.repeat(40);
  assert.throws(() => verifyEvidence(acceptance), /rewrite_fork_mismatch/);
});

test('a blocked candidate may leave all unmeasured versions unset', () => {
  const acceptance = sampleAcceptance();
  acceptance.platforms[0] = {
    platform: 'windows',
    arch: 'x64',
    version: null,
    webview: { engine: 'webview2', version: null },
    packageKind: 'exe',
    verification: {
      status: 'blocked',
      reason: 'Signed candidate is unavailable.',
      evidence: [],
    },
  };
  assert.doesNotThrow(() => verifyEvidence(acceptance));
});

test('a changed source fixture digest fails even if the row and proof agree', () => {
  const repoRoot = fileURLToPath(new URL('../../', import.meta.url));
  assert.throws(
    () => verifyEvidence(sampleAcceptance(), { repoRoot }),
    /fixture_sha256_mismatch/,
  );
});

test('a passing claim must identify an archived receipt and its hash', () => {
  const acceptance = sampleAcceptance();
  acceptance.compatibility[0].evidence[0].recordSha256 = null;
  assert.throws(() => verifyEvidence(acceptance), /evidence_required/);
});

test('the repository check rejects a missing archived receipt', () => {
  const repoRoot = fileURLToPath(new URL('../../', import.meta.url));
  const acceptance = sampleAcceptance();
  const digest = '7fb110f6eb513255a36a68d14f3b00a2ceeffc8b74e6f268b1b90f8c034eeb5d';
  acceptance.legacyFixtures.fixtures[0].sha256 = digest;
  acceptance.compatibility[0].fixtureSha256 = digest;
  acceptance.compatibility[0].evidence[0].fixtureSha256 = digest;
  assert.throws(() => verifyEvidence(acceptance, { repoRoot }), /evidence_record_missing/);
});

test('the CLI validates the committed evidence and reports acceptance counts', () => {
  const script = fileURLToPath(new URL('./verify-evidence.mjs', import.meta.url));
  const run = spawnSync(process.execPath, [script], { encoding: 'utf8' });
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /legacy baseline: \d+\/\d+ passed/);
  assert.match(run.stdout, /signed platforms: \d+\/\d+ passed/);
});
