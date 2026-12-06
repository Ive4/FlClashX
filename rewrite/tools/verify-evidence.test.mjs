import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { verifyEvidence } from './verify-evidence.mjs';

const legacyCommit = '1f808e07816c6f2a0a3267170bdb484a9d25f3ea';
const legacyGitlink = '85f7521025906584e60bbfefa1317787457f48ed';
const fixtureSha256 = 'a'.repeat(64);
const host = { platform: 'windows', arch: 'x64', version: '10.0.19045' };
const webview = { engine: 'webview2', version: '134.0.3124.95' };
const projectRoot = fileURLToPath(new URL('../../', import.meta.url));
const lockFixture = {
  id: 'rust-lockfile',
  kind: 'baseline-source',
  path: 'core/rust/Cargo.lock',
  sha256: '54803ad12af30844c027b6fa613f0ca61a4f7fe9c35f2a840acc22621f1fe695',
};
const sourceFixture = {
  id: 'fusion-source',
  kind: 'baseline-source',
  path: 'core/profile_fusion_test.go',
  sha256: '7fb110f6eb513255a36a68d14f3b00a2ceeffc8b74e6f268b1b90f8c034eeb5d',
};

function sampleAcceptance() {
  return {
    legacyFixtures: {
      legacyCommit,
      legacyGitlink,
      rustReference: {
        version: '0.28.0',
        upstreamCommit: '80816302e7ad8f868fdf1619a11bf3c8121696dd',
        lockFixture: lockFixture.id,
      },
      fixtures: [
        { ...sourceFixture, sha256: fixtureSha256 },
        lockFixture,
      ],
    },
    compatibility: [
      {
        id: 'profile-fusion',
        platform: 'portable',
        scope: 'loopback',
        featureIds: ['F16'],
        fixtureId: 'fusion-source',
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
              targetId: 'lab-device',
              runId: 'signed-install-run',
              record: 'rewrite/acceptance/runs/windows-candidate.json',
              recordSha256: 'f'.repeat(64),
              checks: {
                signedInstall: true,
                css: true,
                input: true,
                bottomNavCssPx: 56,
                safeAreaCssPx: 0,
                stylesheet: { kind: 'tailwind-4', sha256: 'a'.repeat(64), passed: true },
              },
            },
          ],
        },
      },
    ],
  };
}

test('receipt fields alone cannot establish baseline execution', () => {
  assert.throws(() => verifyEvidence(sampleAcceptance()), /evidence_repository_required/);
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
  acceptance.compatibility[0].status = 'pending';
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
    acceptance.compatibility[0].status = 'pending';
    acceptance.platforms[0][field] = value;
    assert.throws(() => verifyEvidence(acceptance), /platform_evidence_mismatch/, field);
  }
});

test('a signed install needs candidate versions and actual UI checks', () => {
  const missingVersion = sampleAcceptance();
  missingVersion.compatibility[0].status = 'pending';
  missingVersion.platforms[0].version = null;
  assert.throws(() => verifyEvidence(missingVersion), /evidence_required/);

  const missingMeasurement = sampleAcceptance();
  missingMeasurement.compatibility[0].status = 'pending';
  delete missingMeasurement.platforms[0].verification.evidence[0].checks.bottomNavCssPx;
  assert.throws(() => verifyEvidence(missingMeasurement), /evidence_required/);
});

test('a signed candidate must use the pinned rewrite fork', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t);
  install.forkCommit = 'e'.repeat(40);
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /rewrite_fork_mismatch/);
});

test('a blocked candidate may leave all unmeasured versions unset', () => {
  const acceptance = sampleAcceptance();
  acceptance.compatibility[0].status = 'pending';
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

function git(root, args, input) {
  return execFileSync('git', args, { cwd: root, encoding: 'utf8', input }).trim();
}

function indexBlob(root, path, bytes) {
  const oid = git(root, ['hash-object', '-w', '--stdin'], bytes);
  git(root, ['update-index', '--add', '--cacheinfo', `100644,${oid},${path}`]);
  return createHash('sha256').update(bytes).digest('hex');
}

const rustPackages = [
  'meow-anytls', 'meow-api', 'meow-common', 'meow-config', 'meow-dns', 'meow-listener',
  'meow-lwip', 'meow-proxy', 'meow-rules', 'meow-transport', 'meow-tunnel', 'meow-trie',
];

function cargo(args, cwd) {
  return execFileSync('cargo', ['+1.100.0', ...args], { cwd, encoding: 'utf8' });
}

function writeFiles(root, files) {
  for (const [path, content] of Object.entries(files)) {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, content);
  }
}

let fixturePin;
let fixtureDirectory;
const fixtureParent = realpathSync(tmpdir());
const originalCargoHome = process.env.CARGO_HOME;
after(() => {
  if (originalCargoHome === undefined) delete process.env.CARGO_HOME;
  else process.env.CARGO_HOME = originalCargoHome;
  if (fixtureDirectory !== undefined && dirname(realpathSync(fixtureDirectory)) === fixtureParent) {
    rmSync(fixtureDirectory, { recursive: true, force: true });
  }
});

function testPin() {
  if (fixturePin !== undefined) return fixturePin;
  fixtureDirectory = mkdtempSync(join(fixtureParent, 'flclash-z11-cargo-'));
  process.env.CARGO_HOME = join(fixtureDirectory, 'cargo');
  const fork = join(fixtureDirectory, 'fork');
  mkdirSync(fork);
  git(fork, ['init', '--quiet']);
  indexBlob(fork, 'Cargo.toml', `[workspace]\nresolver = "3"\nmembers = ${JSON.stringify(rustPackages)}\n`);
  for (const name of rustPackages) {
    indexBlob(fork, `${name}/Cargo.toml`, `[package]\nname = "${name}"\nversion = "0.28.0"\nedition = "2024"\n`);
    indexBlob(fork, `${name}/src/lib.rs`, '');
  }
  const revision = git(fork, ['-c', 'user.name=Fixture Author', '-c', 'user.email=fixture@example.invalid',
    'commit-tree', '--no-gpg-sign', git(fork, ['write-tree']), '-m', 'Synthetic fork']);
  git(fork, ['update-ref', 'HEAD', revision]);
  const url = pathToFileURL(fork).href;
  const pin = `{ git = "${url}", rev = "${revision}" }`;
  const dependencies = rustPackages.map((name) => `${name} = ${pin}`).join('\n');
  const coreManifest = `[package]\nname = "flclash-core"\nversion = "0.1.0"\nedition = "2024"\n\n[dependencies]\n${dependencies}\n`;
  const workspaceManifest = '[workspace]\nresolver = "3"\nmembers = ["src-tauri"]\n';
  const appManifest = '[package]\nname = "candidate-app"\nversion = "0.1.0"\nedition = "2024"\n\n' +
    '[dependencies]\nflclash-core = { path = "../../core/rust" }\n';
  writeFiles(fixtureDirectory, {
    'core/rust/Cargo.toml': coreManifest,
    'core/rust/src/lib.rs': '',
    'rewrite/Cargo.toml': workspaceManifest,
    'rewrite/src-tauri/Cargo.toml': appManifest,
    'rewrite/src-tauri/src/lib.rs': '',
  });
  const core = join(fixtureDirectory, 'core/rust');
  const rewrite = join(fixtureDirectory, 'rewrite');
  cargo(['generate-lockfile'], core);
  cargo(['generate-lockfile', '--offline'], rewrite);
  const workspaceLock = readFileSync(join(rewrite, 'Cargo.lock'), 'utf8');
  const sidecarManifest = appManifest.split('[dependencies]')[0];
  writeFiles(fixtureDirectory, { 'rewrite/src-tauri/Cargo.toml': sidecarManifest });
  cargo(['generate-lockfile', '--offline'], rewrite);
  fixturePin = {
    revision, coreManifest, workspaceManifest, appManifest,
    coreLock: readFileSync(join(core, 'Cargo.lock'), 'utf8'),
    workspaceLock, sidecarManifest, sidecarLock: readFileSync(join(rewrite, 'Cargo.lock'), 'utf8'),
  };
  return fixturePin;
}

function sampleRepository(t, {
  pin = true, mixedPin = false, stagedPin = false, manifestPin = true, workspace = false, sidecar = false,
} = {}) {
  const root = mkdtempSync(join(tmpdir(), 'flclash-z11-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  git(root, ['clone', '--quiet', '--shared', '--no-checkout', projectRoot, '.']);
  git(root, ['read-tree', '--empty']);
  const acceptance = sampleAcceptance();
  const { legacyFixtures, compatibility: [row], platforms: [platform] } = acceptance;
  legacyFixtures.fixtures = [sourceFixture, lockFixture];
  row.fixtureSha256 = sourceFixture.sha256;

  const run = row.evidence[0];
  run.fixtureSha256 = sourceFixture.sha256;
  const install = platform.verification.evidence[0];
  let lockOnlyCommit;
  if (pin) {
    const sources = testPin();
    install.forkCommit = sources.revision;
    const coreLock = mixedPin
      ? sources.coreLock.replace(/\?rev=[0-9a-f]{40}#[0-9a-f]{40}/, `?rev=${'e'.repeat(40)}#${'e'.repeat(40)}`)
      : sources.coreLock;
    indexBlob(root, 'core/rust/Cargo.lock', coreLock);
    lockOnlyCommit = commitIndex(root);
    if (manifestPin) {
      indexBlob(root, 'core/rust/Cargo.toml', sources.coreManifest);
      indexBlob(root, 'core/rust/src/lib.rs', '');
      if (workspace) {
        indexBlob(root, 'rewrite/Cargo.toml', sources.workspaceManifest);
        indexBlob(root, 'rewrite/src-tauri/Cargo.toml', sidecar ? sources.sidecarManifest : sources.appManifest);
        indexBlob(root, 'rewrite/src-tauri/src/lib.rs', '');
        indexBlob(root, 'rewrite/Cargo.lock', sidecar ? sources.sidecarLock : sources.workspaceLock);
      }
    }
    if (!stagedPin) {
      git(root, ['update-ref', 'HEAD', commitIndex(root)]);
    }
  } else {
    git(root, ['update-ref', 'HEAD', legacyCommit]);
  }
  install.appCommit = git(root, ['rev-parse', 'HEAD']);

  function setRunReceipt(changes = {}) {
    const { record, recordSha256, ...claim } = run;
    run.recordSha256 = indexBlob(root, record, JSON.stringify({
      schemaVersion: 1,
      ...claim,
      caseId: row.id,
      platform: row.platform,
      scope: row.scope,
      fixture: legacyFixtures.fixtures.find((item) => item.id === row.fixtureId),
      assertions: row.observed,
      ...changes,
    }));
  }

  function setInstallReceipt(changes = {}) {
    const { record, recordSha256, ...claim } = install;
    install.recordSha256 = indexBlob(root, record, JSON.stringify({
      schemaVersion: 1,
      ...claim,
      scope: 'target',
      ...changes,
    }));
  }

  setRunReceipt();
  setInstallReceipt();
  return { root, acceptance, row, run, platform, install, setRunReceipt, setInstallReceipt, lockOnlyCommit };
}

function commitIndex(root) {
  return git(root, ['-c', 'user.name=Fixture Author', '-c', 'user.email=fixture@example.invalid',
    'commit-tree', git(root, ['write-tree']), '-p', legacyCommit, '-m', 'Test candidate pin']);
}

test('matching typed receipts and a committed candidate pin can pass', (t) => {
  const { root, acceptance } = sampleRepository(t);
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));
});

test('a prebuilt candidate must match the current Release tag and hashes', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t, { pin: false });
  const release = {
    tag: 'v0.30.0-f.2',
    commit: install.forkCommit,
    sha256: { 'FlClashCore-x86_64-pc-windows-msvc.exe': 'a'.repeat(64) },
  };
  indexBlob(root, 'core/meow-release.json', JSON.stringify(release));
  install.appCommit = commitIndex(root);
  git(root, ['update-ref', 'HEAD', install.appCommit]);
  setInstallReceipt();
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));

  release.sha256['FlClashCore-x86_64-pc-windows-msvc.exe'] = 'b'.repeat(64);
  indexBlob(root, 'core/meow-release.json', JSON.stringify(release));
  git(root, ['update-ref', 'HEAD', commitIndex(root)]);
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /candidate_rewrite_fork_mismatch/);
});

test('hashed but unrelated, malformed, or mismatched baseline receipts fail', (t) => {
  const { root, acceptance, run, setRunReceipt } = sampleRepository(t);
  for (const changes of [
    { schemaVersion: 2 }, { level: 'fake' }, { caseId: 'other-case' }, { scope: 'target' },
    { command: 'different test command' }, { platform: 'android' }, { exitCode: 1 },
    { legacyGitlink: 'b'.repeat(40) }, { fixtureSha256: 'e'.repeat(64) },
    { assertions: { runningSources: ['b'] } }, { fixture: { ...sourceFixture, kind: 'portable-fixture' } },
  ]) {
    setRunReceipt(changes);
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /baseline_receipt_mismatch/);
  }
  run.recordSha256 = indexBlob(root, run.record, 'unrelated log line');
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /invalid_evidence_receipt/);
  run.recordSha256 = '0'.repeat(64);
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /evidence_record_sha256_mismatch/);
});

test('a local fake can prove the scoped Android mock case', (t) => {
  const { root, acceptance, row, setRunReceipt } = sampleRepository(t);
  row.platform = 'android';
  row.scope = 'fake';
  setRunReceipt();
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));
});

test('one baseline receipt cannot prove two cases', (t) => {
  const { root, acceptance, row, run } = sampleRepository(t);
  const alias = 'rewrite/acceptance/runs/fusion-run-alias.json';
  git(root, ['update-index', '--add', '--cacheinfo',
    `100644,${git(root, ['rev-parse', `:${run.record}`])},${alias}`]);
  acceptance.compatibility.push({
    ...row,
    id: 'another-fusion-case',
    evidence: [{ ...run, record: alias }],
  });
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /evidence_receipt_reused/);
});

test('a portable input pass binds the exact indexed input bytes and kind', (t) => {
  const { root, acceptance, row, run, setRunReceipt } = sampleRepository(t);
  const path = 'rewrite/fixtures/v1/sample.yaml';
  const sha256 = indexBlob(root, path, 'rules: [MATCH,DIRECT]\n');
  const fixture = { id: 'sample-input', kind: 'portable-fixture', path, sha256 };
  acceptance.legacyFixtures.fixtures.push(fixture);
  row.fixtureId = fixture.id;
  row.fixtureSha256 = sha256;
  run.fixtureSha256 = sha256;
  setRunReceipt();
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));
  setRunReceipt({ fixture: sourceFixture });
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /baseline_receipt_mismatch/);
  indexBlob(root, path, 'rules: [MATCH,REJECT]\n');
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /fixture_sha256_mismatch/);
});

test('target claims require target-scoped execution on the named OS', (t) => {
  const { root, acceptance, row, setRunReceipt } = sampleRepository(t);
  row.platform = 'android';
  row.scope = 'target';
  setRunReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /baseline_evidence_mismatch/);
  row.platform = 'portable';
  setRunReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /baseline_evidence_mismatch/);
});

test('legacy Rust version, upstream revision, and pinned Cargo.lock are checked', (t) => {
  const { root, acceptance } = sampleRepository(t);
  const original = acceptance.legacyFixtures.rustReference;
  for (const change of [
    { version: '0.29.0' }, { upstreamCommit: 'b'.repeat(40) }, { lockFixture: sourceFixture.id },
  ]) {
    acceptance.legacyFixtures.rustReference = { ...original, ...change };
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /legacy_rust_reference_mismatch/);
  }
});

test('signed receipts bind candidate and artifact hashes to measured checks', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t);
  for (const changes of [
    { scope: 'loopback' }, { appCommit: legacyCommit }, { forkCommit: 'b'.repeat(40) },
    { artifactSha256: 'b'.repeat(64) }, { checks: { ...install.checks, input: false } },
    { checks: { ...install.checks, bottomNavCssPx: 12 } },
    { checks: { ...install.checks, stylesheet: { ...install.checks.stylesheet, sha256: 'b'.repeat(64) } } },
  ]) {
    setInstallReceipt(changes);
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /signed_receipt_mismatch/);
  }
});

test('signed claims reject an editable, staged-only or mixed fork pin', (t) => {
  for (const options of [{ pin: false }, { stagedPin: true }, { mixedPin: true }]) {
    const { root, acceptance, install } = sampleRepository(t, options);
    acceptance.legacyFixtures.rustReference.rewriteForkCommit = install.forkCommit;
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /tracked_rewrite_fork_required/);
  }
});

test('a pre-pin candidate commit cannot borrow the current lockfile pin', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t);
  install.appCommit = legacyCommit;
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /candidate_rewrite_fork_mismatch/);
});

test('a lock-only pin cannot certify either app tree', (t) => {
  const canonical = sampleRepository(t, { manifestPin: false });
  assert.throws(
    () => verifyEvidence(canonical.acceptance, { repoRoot: canonical.root }),
    /tracked_rewrite_fork_required/,
  );
  const candidate = sampleRepository(t);
  candidate.install.appCommit = candidate.lockOnlyCommit;
  candidate.setInstallReceipt();
  assert.throws(
    () => verifyEvidence(candidate.acceptance, { repoRoot: candidate.root }),
    /candidate_rewrite_fork_mismatch/,
  );
});

test('a rewrite workspace must resolve the locked dependency graph', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t, { workspace: true });
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));
  const coreManifest = git(root, ['cat-file', 'blob', 'HEAD:core/rust/Cargo.toml']);
  indexBlob(root, 'core/rust/Cargo.toml', coreManifest.replace(/^meow-trie = .*$/m, ''));
  git(root, ['update-ref', 'HEAD', commitIndex(root)]);
  install.appCommit = git(root, ['rev-parse', 'HEAD']);
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /tracked_rewrite_fork_required/);
});

test('the standalone Rust sidecar can supply the rewrite workspace core', (t) => {
  const { root, acceptance } = sampleRepository(t, { workspace: true, sidecar: true });
  assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));
});

test('a direct vendor dependency cannot bypass an otherwise matching workspace pin', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t, { workspace: true });
  const coreManifest = git(root, ['cat-file', 'blob', 'HEAD:core/rust/Cargo.toml']);
  indexBlob(root, 'core/rust/Cargo.toml', coreManifest.replace(
    /^meow-common = .*$/m,
    'meow-common = { path = "vendor/meow-common" }',
  ));
  git(root, ['update-ref', 'HEAD', commitIndex(root)]);
  install.appCommit = git(root, ['rev-parse', 'HEAD']);
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /tracked_rewrite_fork_required/);
});

test('a workspace member cannot reuse a meow dependency name for a local crate', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t, { workspace: true });
  const path = 'rewrite/src-tauri/Cargo.toml';
  const manifest = git(root, ['cat-file', 'blob', `HEAD:${path}`]);
  indexBlob(root, path, `${manifest}\nmeow-common = { package = "alternate-core", path = "../alternate" }\n`);
  indexBlob(root, 'rewrite/alternate/Cargo.toml', '[package]\nname = "alternate-core"\nversion = "0.1.0"\n');
  indexBlob(root, 'rewrite/alternate/src/lib.rs', '');
  git(root, ['checkout-index', '--all', '--force']);
  const workspace = join(root, 'rewrite');
  cargo(['generate-lockfile', '--offline'], workspace);
  indexBlob(root, 'rewrite/Cargo.lock', readFileSync(join(workspace, 'Cargo.lock')));
  const graph = JSON.parse(cargo(['metadata', '--format-version=1', '--locked', '--offline'], workspace));
  assert.equal(graph.packages.filter(({ name }) => rustPackages.includes(name)).length, rustPackages.length);
  assert.ok(graph.packages.some(({ name, source }) => name === 'alternate-core' && source === null));
  install.appCommit = commitIndex(root);
  git(root, ['update-ref', 'HEAD', install.appCommit]);
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /tracked_rewrite_fork_required/);
});

test('a tree containing the pin cannot masquerade as the app commit', (t) => {
  const { root, acceptance, install, setInstallReceipt } = sampleRepository(t);
  install.appCommit = git(root, ['rev-parse', 'HEAD^{tree}']);
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /candidate_commit_required/);
});

test('an original hash alone does not prove a below-floor retest', (t) => {
  const { root, acceptance, platform, install, setInstallReceipt } = sampleRepository(t);
  platform.webview = { engine: 'webview2', version: '110.0.0.0' };
  install.webview = platform.webview;
  install.checks.stylesheet = {
    kind: 'compatibility-retest', sha256: 'b'.repeat(64), originalSha256: 'a'.repeat(64), passed: true,
  };
  setInstallReceipt();
  assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /webview_compatibility_retest_required/);
});

test('below-floor CSS needs distinct archived executions on the same build and target', (t) => {
  const { root, acceptance, platform, install, setInstallReceipt } = sampleRepository(t);
  for (const webview of [
    { engine: 'webview2', version: '110.0.0.0' },
    { engine: 'wkwebview', version: '17614.1.2', safariVersion: '16.3' },
  ]) {
    platform.platform = webview.engine === 'wkwebview' ? 'macos' : 'windows';
    platform.packageKind = webview.engine === 'wkwebview' ? 'dmg' : 'exe';
    Object.assign(install, { platform: platform.platform, packageKind: platform.packageKind, webview });
    platform.webview = webview;
    const original = { kind: 'tailwind-4', sha256: 'a'.repeat(64), passed: true };
    install.checks.stylesheet = original;
    setInstallReceipt();
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /webview_compatibility_retest_required/);

    install.checks.stylesheet = {
      kind: 'compatibility-retest', sha256: 'b'.repeat(64), originalSha256: original.sha256, passed: true,
    };
    setInstallReceipt();
    const { platform: name, arch, version, packageKind, appCommit, artifactSha256, forkCommit, targetId } = install;
    const observation = {
      level: 'webview-original-observation',
      platform: name, arch, version, packageKind, appCommit, artifactSha256, forkCommit, webview, targetId,
      runId: 'original-build-run',
      stylesheet: { ...original, passed: false },
    };
    const record = 'rewrite/acceptance/runs/windows-original.json';
    const archiveOriginal = (changes = {}, receiptChanges = {}) => {
      const claim = { ...observation, ...changes };
      const receipt = JSON.stringify({ schemaVersion: 1, scope: 'target', ...claim, ...receiptChanges });
      platform.verification.evidence = [install, { ...claim, record, recordSha256: indexBlob(root, record, receipt) }];
    };
    archiveOriginal();
    assert.doesNotThrow(() => verifyEvidence(acceptance, { repoRoot: root }));

    for (const changes of [
      { runId: install.runId },
      { webview: { ...webview, version: '999.0' } },
      { artifactSha256: '0'.repeat(64) },
      { appCommit: legacyCommit },
      { arch: 'arm64' },
      { targetId: 'other-device' },
      { stylesheet: { ...original, sha256: 'b'.repeat(64) } },
    ]) {
      archiveOriginal(changes);
      assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /webview_compatibility_retest_required/);
    }
    archiveOriginal({}, { runId: 'unrelated-run' });
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /webview_original_receipt_mismatch/);
    archiveOriginal();
    platform.verification.evidence[1].recordSha256 = '0'.repeat(64);
    assert.throws(() => verifyEvidence(acceptance, { repoRoot: root }), /evidence_record_sha256_mismatch/);
  }
});

const rustBackupCodec = process.env.FLCLASH_Z11_RUST_BACKUP_CODEC;
test('pinned legacy XZ is accepted by the Rust backup codec and corrupt input is rejected', {
  skip: rustBackupCodec ? false : 'Set FLCLASH_Z11_RUST_BACKUP_CODEC to the local pinned Rust executable',
}, () => {
  const source = git(projectRoot, ['cat-file', 'blob', `${legacyCommit}:test/common/backup_xz_test.dart`]);
  const encoded = source.match(/base64Decode\(\s*'([A-Za-z0-9+/=]+)'/)?.[1];
  assert.ok(encoded, 'the baseline test contains the reference XZ');
  const bytes = Buffer.from(encoded, 'base64');
  assert.equal(
    createHash('sha256').update(bytes).digest('hex'),
    '155c69d410b5ff672337c0e44a220ac97295eac025c6cd4f9c49fa310e2a6dd2',
  );
  const decompress = (data) => {
    const response = execFileSync(rustBackupCodec, ['--backup-codec'], {
      input: JSON.stringify({ version: 1, operation: 'decompress', data: data.toString('base64') }),
      encoding: 'utf8',
      timeout: 10000,
    });
    return JSON.parse(response);
  };
  assert.equal(Buffer.from(decompress(bytes).data, 'base64').toString(), 'FlClashX reference fixture\n'.repeat(20));
  bytes[8] ^= 1;
  assert.deepEqual(decompress(bytes), { error: 'invalidBackup' });
});
