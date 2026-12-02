import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';

import {
  selectWindowsBuildTrace, verifyBuildTrace, verifyEmbeddedWintun, verifyWindowsPayload, windowsTakeoverPayload,
} from './verify-package.mjs';

const [mode, ...inputs] = process.argv.slice(2);
const digest = (file) => createHash('sha256').update(readFileSync(file)).digest('hex');
const installerFiles = ['uninstall.exe', ...[
  'System.dll', 'modern-wizard.bmp', 'nsDialogs.dll', 'nsis_tauri_utils.dll', 'StartMenu.dll', 'NSISdl.dll',
].map((name) => '$PLUGINSDIR/' + name)];

function requireX64(path) {
  const pe = readFileSync(path);
  const offset = pe.readUInt32LE(0x3c);
  if (pe.readUInt32LE(offset) !== 0x4550 || pe.readUInt16LE(offset + 4) !== 0x8664) {
    throw new Error('Expected an x64 PE image: ' + basename(path));
  }
}

function verifyArchive(sevenZip, file, extras, extracted, hashes, payload = Object.keys(hashes)) {
  const listing = execFileSync(sevenZip, ['l', '-slt', '-ba', file], { encoding: 'utf8' });
  const entries = [...listing.matchAll(/^Path = (.+?)\r?$/gm)].map(([, name]) => name.replaceAll('\\', '/')).sort();
  const allowed = [...payload, ...extras].sort();
  if (JSON.stringify(entries) !== JSON.stringify(allowed)) {
    throw new Error('Unexpected archive entries: ' + entries.join(', '));
  }
  execFileSync(sevenZip, ['x', '-y', '-o' + extracted, file, ...payload]);
  verifyWindowsPayload(extracted, hashes, payload);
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
  const [sevenZip, installer, portable, host, core, work] = inputs;
  const binaryHashes = { 'flclash-tauri.exe': digest(host), 'FlClashCore.exe': digest(core) };
  for (const path of [host, core]) requireX64(path);
  for (const [file, extras, directory] of [[installer, installerFiles, 'installer'], [portable, [], 'portable']]) {
    verifyArchive(sevenZip, file, extras, join(work, directory), binaryHashes);
  }
  const pins = new Set();
  for (const lock of ['../Cargo.lock', '../../core/rust/Cargo.lock']) {
    const text = readFileSync(new URL(lock, import.meta.url), 'utf8');
    const matches = [...text.matchAll(/^source = "git\+https:\/\/github\.com\/Ive4\/meow-rs\.git\?rev=([0-9a-f]{40})#\1"$/gm)];
    if (!matches.length) throw new Error('Missing fork pin in ' + lock);
    for (const match of matches) pins.add(match[1]);
  }
  if (pins.size !== 1) throw new Error('Core and host fork pins differ');
  writeFileSync(join(dirname(installer), 'package-manifest.json'), JSON.stringify({
    target: 'x86_64-pc-windows-msvc', forkCommit: [...pins][0], signed: false,
    node: process.version, npm: '12.2.0', rust: '1.100.0', binaryHashes,
    package: basename(installer), packageHash: digest(installer),
    portable: basename(portable), portableHash: digest(portable),
  }, null, 2));
} else if (mode === 'takeover') {
  const [sevenZip, installer, staged, work, payloadTrust] = inputs;
  const binaryHashes = Object.fromEntries(windowsTakeoverPayload.map((name) => {
    const path = join(staged, name);
    requireX64(path);
    return [name, digest(path)];
  }));
  verifyEmbeddedWintun(
    readFileSync(join(staged, 'FlClashCore.exe')),
    readFileSync(join(staged, 'wintun.dll')),
  );
  const maintenanceHelper = '$PLUGINSDIR/flclash-installer-helper.exe';
  verifyArchive(sevenZip, installer, [...installerFiles, '$PLUGINSDIR/nsExec.dll', maintenanceHelper],
    join(work, 'installer'), binaryHashes, windowsTakeoverPayload);
  const maintenance = join(work, 'maintenance');
  execFileSync(sevenZip, ['x', '-y', '-o' + maintenance, installer, maintenanceHelper.replaceAll('/', '\\')]);
  if (digest(join(maintenance, maintenanceHelper)) !== binaryHashes['flclash-helper.exe']) {
    throw new Error('The embedded Windows maintenance helper differs from the installed helper');
  }
  writeFileSync(join(dirname(installer), 'takeover-package-manifest.json'), JSON.stringify({
    target: 'x86_64-pc-windows-msvc', installMode: 'perMachine', payloadTrust, installerSigned: false,
    binaryHashes, package: basename(installer), packageHash: digest(installer),
  }, null, 2));
} else {
  throw new Error('Expected packages, takeover or trace');
}
