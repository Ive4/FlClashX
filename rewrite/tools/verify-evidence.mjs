import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

const legacyCommit = '1f808e07816c6f2a0a3267170bdb484a9d25f3ea';
const legacyGitlink = '85f7521025906584e60bbfefa1317787457f48ed';
const statuses = new Set(['pending', 'blocked', 'failed', 'passed']);
const evidenceLevels = new Set([
  'source-inspection',
  'executed-baseline',
  'fake',
  'loopback',
  'local-environment',
  'real-signed-install',
]);
const sha256 = /^[0-9a-f]{64}$/;
const gitSha = /^[0-9a-f]{40}$/;

function requireEvidence(condition, code, id) {
  if (!condition) throw new Error(`${code}: ${id}`);
}

function hasText(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function matches(value, pattern) {
  return typeof value === 'string' && pattern.test(value);
}

function isFilePath(path) {
  if (!hasText(path)) return false;
  const segments = path.split('/');
  return segments.length > 1 && segments.every(
    (part) => /^[a-zA-Z0-9_.-]+$/.test(part) && part !== '.' && part !== '..',
  );
}

function fileHash(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function indexedBlob(repoRoot, path, id, missingCode) {
  try {
    return execFileSync('git', ['cat-file', 'blob', `:${path}`], {
      cwd: repoRoot,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (error) {
    if (error.status === null) throw error;
    throw new Error(`${missingCode}: ${id}`, { cause: error });
  }
}

function verifyLegacyIdentity(record, id) {
  requireEvidence(record.legacyCommit === legacyCommit, 'legacy_commit_mismatch', id);
  requireEvidence(record.legacyGitlink === legacyGitlink, 'legacy_gitlink_mismatch', id);
}

function verifyFixture(fixture, repoRoot) {
  const { id, kind, path, sha256: digest } = fixture;
  requireEvidence(isFilePath(path), 'invalid_fixture_path', id);
  requireEvidence(
    kind === 'baseline-source' || (kind === 'portable-fixture' && path.startsWith('rewrite/fixtures/v1/')),
    'invalid_fixture_kind',
    id,
  );
  requireEvidence(matches(digest, sha256), 'invalid_fixture_sha256', id);
  if (repoRoot === undefined) return;

  const bytes = kind === 'baseline-source'
    ? execFileSync('git', ['cat-file', 'blob', `${legacyCommit}:${path}`], { cwd: repoRoot })
    : indexedBlob(repoRoot, path, id, 'fixture_missing');
  requireEvidence(fileHash(bytes) === digest, 'fixture_sha256_mismatch', id);
}

function verifyReceipt(proof, repoRoot, id) {
  const { record, recordSha256 } = proof;
  requireEvidence(
    isFilePath(record) && record.startsWith('rewrite/acceptance/') && matches(recordSha256, sha256),
    'evidence_required',
    id,
  );
  if (repoRoot === undefined) return;

  const receipt = indexedBlob(repoRoot, record, id, 'evidence_record_missing');
  requireEvidence(fileHash(receipt) === recordSha256, 'evidence_record_sha256_mismatch', id);
}

function verifyStatus({ status, evidence }, id) {
  requireEvidence(statuses.has(status), 'invalid_status', id);
  requireEvidence(
    Array.isArray(evidence) && evidence.every((item) => evidenceLevels.has(item?.level)),
    'invalid_evidence',
    id,
  );
}

function verifyCompatibility(row, fixtureDigests, repoRoot) {
  const { id, platform, featureIds, fixtureSha256, expected, observed, status, evidence } = row;
  verifyStatus(row, id);
  requireEvidence(hasText(platform) && expected != null, 'invalid_compatibility_row', id);
  requireEvidence(
    Array.isArray(featureIds) && featureIds.length > 0 &&
      featureIds.every((feature) => matches(feature, /^F(?:0[1-9]|[1-5]\d|6[0-3])$/)),
    'invalid_feature_ids',
    id,
  );
  requireEvidence(fixtureDigests.has(fixtureSha256), 'fixture_sha256_mismatch', id);

  const runs = evidence.filter((item) => item.level === 'executed-baseline');
  for (const run of runs) {
    verifyLegacyIdentity(run, id);
    requireEvidence(run.fixtureSha256 === fixtureSha256, 'fixture_sha256_mismatch', id);
    requireEvidence(platform === 'portable' || run.host?.platform === platform, 'baseline_evidence_mismatch', id);
  }

  if (status !== 'passed') return;
  const proof = runs.find(({ host, command, exitCode }) =>
    host && hasText(host.platform) && hasText(host.arch) && hasText(host.version) &&
    hasText(command) && exitCode === 0
  );
  requireEvidence(proof !== undefined, 'evidence_required', id);
  requireEvidence(isDeepStrictEqual(expected, observed), 'observation_mismatch', id);
  verifyReceipt(proof, repoRoot, id);
}

function verifyPlatform(row, id, rewriteForkCommit, repoRoot) {
  const { platform, arch, version, webview, packageKind, verification } = row;
  requireEvidence(verification != null, 'invalid_platform_row', id);
  const { status, reason, evidence } = verification;
  verifyStatus(verification, id);
  requireEvidence(
    [platform, arch, packageKind, webview?.engine].every(hasText) &&
      (version === null || hasText(version)) &&
      (webview.version === null || hasText(webview.version)),
    'invalid_platform_row',
    id,
  );
  if (status === 'blocked') requireEvidence(hasText(reason), 'blocker_required', id);
  if (status === 'passed') {
    requireEvidence(hasText(version) && hasText(webview.version), 'evidence_required', id);
  }

  const installs = evidence.filter((item) => item.level === 'real-signed-install');
  for (const install of installs) {
    requireEvidence(
      install.platform === platform && install.arch === arch && install.version === version &&
        isDeepStrictEqual(install.webview, webview) && install.packageKind === packageKind,
      'platform_evidence_mismatch',
      id,
    );
  }

  if (status !== 'passed') return;
  const proof = installs.find(({ appCommit, forkCommit, artifactSha256, checks }) =>
    matches(appCommit, gitSha) && matches(forkCommit, gitSha) && matches(artifactSha256, sha256) &&
    checks?.signedInstall === true && checks.css === true && checks.input === true &&
    Number.isFinite(checks.bottomNavCssPx) && checks.bottomNavCssPx > 0
  );
  requireEvidence(proof !== undefined, 'evidence_required', id);
  requireEvidence(proof.forkCommit === rewriteForkCommit, 'rewrite_fork_mismatch', id);
  verifyReceipt(proof, repoRoot, id);
}

function verifyRows(rows, key, verify, name) {
  requireEvidence(Array.isArray(rows) && rows.length > 0, 'rows_required', name);
  const seen = new Set();
  for (const row of rows) {
    const id = key(row);
    requireEvidence(hasText(id) && !seen.has(id), 'invalid_or_duplicate_id', id);
    verify(row, id);
    seen.add(id);
  }
}

export function verifyEvidence({ legacyFixtures, compatibility, platforms }, { repoRoot } = {}) {
  verifyLegacyIdentity(legacyFixtures, 'legacy-fixtures');
  const { rewriteForkCommit } = legacyFixtures.rustReference;
  requireEvidence(
    rewriteForkCommit === null || matches(rewriteForkCommit, gitSha),
    'invalid_rewrite_fork',
    'legacy-fixtures',
  );
  if (repoRoot !== undefined) {
    const tree = execFileSync('git', ['ls-tree', legacyCommit, 'core/Clash.Meta'], {
      cwd: repoRoot,
      encoding: 'utf8',
    });
    requireEvidence(
      tree.trimEnd() === `160000 commit ${legacyGitlink}\tcore/Clash.Meta`,
      'legacy_gitlink_mismatch',
      'pinned Git tree',
    );
  }

  verifyRows(legacyFixtures.fixtures, (row) => row.id, (row) => verifyFixture(row, repoRoot), 'fixtures');
  const fixtureDigests = new Set(legacyFixtures.fixtures.map((row) => row.sha256));
  verifyRows(compatibility, (row) => row.id, (row) => verifyCompatibility(row, fixtureDigests, repoRoot), 'compatibility');
  verifyRows(
    platforms,
    (row) => `${row.platform}/${row.arch}/${row.packageKind}/${row.version ?? 'pending'}`,
    (row, id) => verifyPlatform(row, id, rewriteForkCommit, repoRoot),
    'platforms',
  );
}

function readAcceptance(name) {
  return JSON.parse(readFileSync(new URL(`../acceptance/${name}.json`, import.meta.url), 'utf8'));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const legacyFixtures = readAcceptance('legacy-fixtures');
  const compatibility = readAcceptance('compatibility');
  const platforms = readAcceptance('platforms');
  verifyEvidence({ legacyFixtures, compatibility, platforms }, {
    repoRoot: fileURLToPath(new URL('../../', import.meta.url)),
  });
  const baselinePassed = compatibility.filter((row) => row.status === 'passed').length;
  const platformsPassed = platforms.filter((row) => row.verification.status === 'passed').length;
  console.log(`legacy baseline: ${baselinePassed}/${compatibility.length} passed`);
  console.log(`signed platforms: ${platformsPassed}/${platforms.length} passed`);
}
