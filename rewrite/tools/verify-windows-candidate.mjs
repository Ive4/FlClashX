import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';

import {
  selectWindowsBuildTrace, verifyBuildTrace, verifyEmbeddedWintun, verifyWindowsMachine, verifyWindowsPayload,
  windowsTakeoverPayload,
} from './verify-package.mjs';

const [mode, ...inputs] = process.argv.slice(2);
const x64 = 'x86_64-pc-windows-msvc';
const digest = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const installerFiles = ['uninstall.exe', ...[
  'System.dll', 'modern-wizard.bmp', 'nsDialogs.dll', 'nsis_tauri_utils.dll', 'StartMenu.dll', 'NSISdl.dll',
].map((name) => '$PLUGINSDIR/' + name)];

function verifyArchive(sevenZip, file, extras, extracted, hashes, payloadDirectory = '') {
  const payload = Object.keys(hashes);
  const archivePayload = payload.map((name) => payloadDirectory ? `${payloadDirectory}/${name}` : name);
  const listing = execFileSync(sevenZip, ['l', '-slt', '-ba', file], { encoding: 'utf8' });
  const entries = [...listing.matchAll(/^Path = (.+?)\r?$/gm)].map(([, name]) => name.replaceAll('\\', '/')).sort();
  const allowed = [...archivePayload, ...extras].sort();
  if (JSON.stringify(entries) !== JSON.stringify(allowed)) {
    throw new Error('Unexpected archive entries: ' + entries.join(', '));
  }
  execFileSync(sevenZip, ['x', '-y', '-o' + extracted, file, ...archivePayload.map((name) => name.replaceAll('/', '\\'))]);
  verifyWindowsPayload(join(extracted, payloadDirectory), hashes, payload);
}

if (mode === 'trace') {
  const [trace, starts, rootPid, parentPid] = inputs;
  const records = starts
    ? selectWindowsBuildTrace(JSON.parse(readFileSync(starts, 'utf8')), Number(rootPid), Number(parentPid))
    : JSON.parse(readFileSync(trace, 'utf8'));
  verifyBuildTrace(records);
  const names = new Set(records.map(({ executable }) => executable.toLowerCase()));
  for (const name of ['node.exe', 'cargo.exe', 'rustc.exe', 'makensis.exe', 'dumpbin.exe', '7z.exe']) {
    if (!names.has(name)) throw new Error('Missing build descendant ' + name);
  }
  if (starts) writeFileSync(trace, JSON.stringify(records, null, 2) + '\n');
} else if (mode === 'packages') {
  const [sevenZip, installer, portable, host, core, work, target = x64] = inputs;
  const binaryHashes = { 'flclash-tauri.exe': digest(host), 'FlClashCore.exe': digest(core) };
  for (const path of [host, core]) verifyWindowsMachine(readFileSync(path), target, basename(path));
  for (const [file, extras, directory] of [[installer, installerFiles, 'installer'], [portable, [], 'portable']]) {
    verifyArchive(sevenZip, file, extras, join(work, directory), binaryHashes);
  }
  const release = JSON.parse(readFileSync(new URL('../../core/meow-release.json', import.meta.url), 'utf8'));
  if (binaryHashes['FlClashCore.exe'] !== release.sha256[`FlClashCore-${target}.exe`]) {
    throw new Error('Packaged Core does not match the pinned meow-rs release');
  }
  writeFileSync(join(dirname(installer), 'package-manifest.json'), JSON.stringify({
    target, forkCommit: release.commit, coreRelease: release.tag, signed: false, node: process.version, binaryHashes,
    package: basename(installer), packageHash: digest(installer),
    portable: basename(portable), portableHash: digest(portable),
  }, null, 2));
} else if (mode === 'takeover') {
  const [sevenZip, installer, staged, work, payloadTrust, target = x64] = inputs;
  const binaryHashes = Object.fromEntries(windowsTakeoverPayload.map((name) => {
    const path = join(staged, name);
    verifyWindowsMachine(readFileSync(path), target, name);
    return [name, digest(path)];
  }));
  verifyEmbeddedWintun(
    readFileSync(join(staged, 'FlClashCore.exe')),
    readFileSync(join(staged, 'wintun.dll')),
  );
  const maintenanceHelper = '$PLUGINSDIR/flclash-installer-helper.exe';
  verifyArchive(sevenZip, installer, [...installerFiles, '$PLUGINSDIR/nsExec.dll', maintenanceHelper],
    join(work, 'installer'), binaryHashes, '$PLUGINSDIR');
  const maintenance = join(work, 'maintenance');
  execFileSync(sevenZip, ['x', '-y', '-o' + maintenance, installer, maintenanceHelper.replaceAll('/', '\\')]);
  if (digest(join(maintenance, maintenanceHelper)) !== binaryHashes['flclash-helper.exe']) {
    throw new Error('The embedded Windows maintenance helper differs from the installed helper');
  }
  writeFileSync(join(dirname(installer), 'takeover-package-manifest.json'), JSON.stringify({
    target, installMode: 'perMachine', payloadTrust, installerSigned: false,
    binaryHashes, package: basename(installer), packageHash: digest(installer),
  }, null, 2));
} else {
  throw new Error('Expected packages, takeover or trace');
}
