import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

const legacyCommit = '1f808e07816c6f2a0a3267170bdb484a9d25f3ea';
const legacyGitlink = '85f7521025906584e60bbfefa1317787457f48ed';
const legacyRustVersion = '0.28.0';
const legacyRustCommit = '80816302e7ad8f868fdf1619a11bf3c8121696dd';
const rustLockPath = 'core/rust/Cargo.lock';
const legacyLockHash = '54803ad12af30844c027b6fa613f0ca61a4f7fe9c35f2a840acc22621f1fe695';
const rustPackages = new Set([
  'meow-anytls', 'meow-api', 'meow-common', 'meow-config', 'meow-dns', 'meow-listener',
  'meow-lwip', 'meow-proxy', 'meow-rules', 'meow-transport', 'meow-tunnel',
]);
const scopes = new Set(['portable', 'fake', 'loopback', 'target']);
const platformEngines = {
  windows: 'webview2',
  macos: 'wkwebview',
  ios: 'wkwebview',
  android: 'android-webview',
};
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
const engineVersion = /^\d+(?:\.\d+){1,4}$/;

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

function readGitObject(repoRoot, type, object) {
  try {
    return execFileSync('git', ['cat-file', type, object], {
      cwd: repoRoot,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
  } catch (error) {
    if (error.status === 128) return undefined;
    throw error;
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

  const tree = kind === 'baseline-source' ? legacyCommit : '';
  const bytes = readGitObject(repoRoot, 'blob', `${tree}:${path}`);
  requireEvidence(bytes !== undefined, 'fixture_missing', id);
  requireEvidence(fileHash(bytes) === digest, 'fixture_sha256_mismatch', id);
}

function readReceipt(proof, repoRoot, usedReceipts, id) {
  const { record, recordSha256 } = proof;
  requireEvidence(
    isFilePath(record) && record.startsWith('rewrite/acceptance/') && record.endsWith('.json') &&
      matches(recordSha256, sha256),
    'evidence_required',
    id,
  );
  requireEvidence(repoRoot !== undefined, 'evidence_repository_required', id);
  requireEvidence(
    !usedReceipts.has(record) && !usedReceipts.has(recordSha256),
    'evidence_receipt_reused',
    id,
  );
  const bytes = readGitObject(repoRoot, 'blob', `:${record}`);
  requireEvidence(bytes !== undefined, 'evidence_record_missing', id);
  requireEvidence(fileHash(bytes) === recordSha256, 'evidence_record_sha256_mismatch', id);
  let receipt;
  try {
    receipt = JSON.parse(bytes.toString('utf8'));
  } catch (error) {
    throw new Error(`invalid_evidence_receipt: ${id}`, { cause: error });
  }
  usedReceipts.add(record);
  usedReceipts.add(recordSha256);
  return receipt;
}

function verifyStatus({ status, evidence }, id) {
  requireEvidence(statuses.has(status), 'invalid_status', id);
  requireEvidence(
    Array.isArray(evidence) && evidence.every((item) => evidenceLevels.has(item?.level)),
    'invalid_evidence',
    id,
  );
}

function verifyCompatibility(row, fixtures, repoRoot, usedReceipts) {
  const { id, platform, scope, featureIds, fixtureId, fixtureSha256, expected, observed, status, evidence } = row;
  verifyStatus(row, id);
  requireEvidence(
    hasText(platform) && scopes.has(scope) &&
      expected !== null && typeof expected === 'object' && !Array.isArray(expected) &&
      Object.keys(expected).length > 0,
    'invalid_compatibility_row',
    id,
  );
  requireEvidence(
    Array.isArray(featureIds) && featureIds.length > 0 &&
      featureIds.every((feature) => matches(feature, /^F(?:0[1-9]|[1-5]\d|6[0-3])$/)),
    'invalid_feature_ids',
    id,
  );
  const fixture = fixtures.get(fixtureId);
  requireEvidence(fixture && fixture.sha256 === fixtureSha256, 'fixture_sha256_mismatch', id);

  const runs = evidence.filter((item) => item.level === 'executed-baseline');
  for (const run of runs) {
    verifyLegacyIdentity(run, id);
    requireEvidence(run.fixtureSha256 === fixtureSha256, 'fixture_sha256_mismatch', id);
    const platformMatches = scope === 'target'
      ? platform !== 'portable' && run.host?.platform === platform
      : scope === 'fake' || platform === 'portable' || run.host?.platform === platform;
    requireEvidence(platformMatches, 'baseline_evidence_mismatch', id);
  }

  if (status !== 'passed') return;
  requireEvidence(runs.length === 1, 'evidence_required', id);
  const proof = runs[0];
  const { host, command, exitCode } = proof;
  requireEvidence(
    host && [host.platform, host.arch, host.version, command].every(hasText) && exitCode === 0,
    'evidence_required',
    id,
  );
  requireEvidence(isDeepStrictEqual(expected, observed), 'observation_mismatch', id);
  const receipt = readReceipt(proof, repoRoot, usedReceipts, id);
  requireEvidence(isDeepStrictEqual(receipt, {
    schemaVersion: 1,
    level: 'executed-baseline',
    caseId: id,
    platform,
    scope,
    legacyCommit,
    legacyGitlink,
    fixtureSha256,
    fixture,
    host,
    command,
    exitCode,
    assertions: observed,
  }), 'baseline_receipt_mismatch', id);
}

function trackedRustFork(repoRoot, revision) {
  const lock = readGitObject(repoRoot, 'blob', `${revision}:${rustLockPath}`)?.toString('utf8');
  if (!lock) return undefined;

  const packages = new Map();
  for (const section of lock.split(/^\[\[package\]\]\r?$/m).slice(1)) {
    const name = section.match(/^name = "([^"]+)"\r?$/m)?.[1];
    if (!rustPackages.has(name)) continue;
    const source = section.match(/^source = "(git\+[^"\s]+#[0-9a-f]{40})"\r?$/m)?.[1];
    if (!source || packages.has(name)) return undefined;
    packages.set(name, source);
  }
  const sources = new Set(packages.values());
  if (packages.size !== rustPackages.size || sources.size !== 1) return undefined;
  return sources.values().next().value;
}

function verifyStylesheet(webview, stylesheet, id) {
  const apple = webview.engine === 'wkwebview';
  const comparable = apple ? webview.safariVersion : webview.version;
  requireEvidence(
    matches(webview.version, engineVersion) && matches(comparable, engineVersion),
    'invalid_webview_version',
    id,
  );
  const [major, minor] = comparable.split('.').map(Number);
  const meetsFloor = apple ? major > 16 || (major === 16 && minor >= 4) : major >= 111;
  requireEvidence(
    stylesheet?.passed === true && matches(stylesheet.sha256, sha256),
    'evidence_required',
    id,
  );
  if (meetsFloor && stylesheet.kind === 'tailwind-4') return;
  requireEvidence(
    stylesheet.kind === 'compatibility-retest' &&
      matches(stylesheet.originalSha256, sha256) && stylesheet.originalSha256 !== stylesheet.sha256,
    'webview_compatibility_retest_required',
    id,
  );
}

function verifyPlatform(row, id, repoRoot, usedReceipts) {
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
  requireEvidence(installs.length === 1, 'evidence_required', id);
  const proof = installs[0];
  const { appCommit, forkCommit, artifactSha256, checks } = proof;
  requireEvidence(
    matches(appCommit, gitSha) && matches(forkCommit, gitSha) && matches(artifactSha256, sha256) &&
    checks?.signedInstall === true && checks.css === true && checks.input === true &&
    Number.isFinite(checks.bottomNavCssPx) && checks.bottomNavCssPx > 0 &&
    Number.isFinite(checks.safeAreaCssPx) && checks.safeAreaCssPx >= 0,
    'evidence_required',
    id,
  );
  requireEvidence(platformEngines[platform] === webview.engine, 'invalid_webview_engine', id);
  verifyStylesheet(webview, checks.stylesheet, id);
  const receipt = readReceipt(proof, repoRoot, usedReceipts, id);
  requireEvidence(isDeepStrictEqual(receipt, {
    schemaVersion: 1,
    level: 'real-signed-install',
    scope: 'target',
    platform,
    arch,
    version,
    webview,
    packageKind,
    appCommit,
    forkCommit,
    artifactSha256,
    checks,
  }), 'signed_receipt_mismatch', id);
  const trackedSource = trackedRustFork(repoRoot, 'HEAD');
  requireEvidence(trackedSource !== undefined, 'tracked_rewrite_fork_required', id);
  requireEvidence(trackedSource.endsWith(`#${forkCommit}`), 'rewrite_fork_mismatch', id);
  const appObjectType = readGitObject(repoRoot, '-t', appCommit)?.toString('utf8').trim();
  requireEvidence(appObjectType === 'commit', 'candidate_commit_required', id);
  requireEvidence(trackedRustFork(repoRoot, appCommit) === trackedSource, 'candidate_rewrite_fork_mismatch', id);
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
  const fixtures = new Map(legacyFixtures.fixtures.map((row) => [row.id, row]));
  const rust = legacyFixtures.rustReference;
  const lock = fixtures.get(rust?.lockFixture);
  requireEvidence(
    rust?.version === legacyRustVersion && rust.upstreamCommit === legacyRustCommit &&
      lock?.kind === 'baseline-source' && lock.path === rustLockPath && lock.sha256 === legacyLockHash,
    'legacy_rust_reference_mismatch',
    'legacy-fixtures',
  );
  const usedReceipts = new Set();
  verifyRows(
    compatibility,
    (row) => row.id,
    (row) => verifyCompatibility(row, fixtures, repoRoot, usedReceipts),
    'compatibility',
  );
  verifyRows(
    platforms,
    (row) => `${row.platform}/${row.arch}/${row.packageKind}/${row.version ?? 'pending'}`,
    (row, id) => verifyPlatform(row, id, repoRoot, usedReceipts),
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
