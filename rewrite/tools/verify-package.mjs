import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const windowsBinaries = ['flclash-tauri.exe', 'FlClashCore.exe'];
export const windowsTakeoverPayload = [...windowsBinaries, 'flclash-helper.exe', 'wintun.dll'];
const nativeExtension = /\.(exe|dll|so|dylib|sys|ocx|node|com)$/i;
const windowsMachine = new Map([
  ['x86_64-pc-windows-msvc', 0x8664],
  ['aarch64-pc-windows-msvc', 0xaa64],
]);

export function verifyWindowsMachine(image, target, name) {
  const machine = windowsMachine.get(target);
  if (machine === undefined) throw new Error(`unsupported_windows_target: ${target}`);
  const offset = image.length >= 0x40 && image.readUInt16LE(0) === 0x5a4d ? image.readUInt32LE(0x3c) : 0;
  if (offset < 0x40 || offset > image.length - 6 || image.readUInt32LE(offset) !== 0x4550 ||
      image.readUInt16LE(offset + 4) !== machine) {
    throw new Error(`Expected PE image for ${target}: ${name}`);
  }
}

export function verifyWindowsPayload(root, expectedHashes, payload = windowsBinaries) {
  const expected = new Set(payload.map((name) => name.toLowerCase()));
  const observed = {};
  function visit(directory, relativeDirectory = '') {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      const relative = relativeDirectory + entry.name;
      if (entry.isSymbolicLink() || !lstatSync(path).isFile() && !entry.isDirectory()) {
        throw new Error(`unexpected_payload_entry: ${relative}`);
      }
      if (entry.isDirectory()) {
        visit(path, relative + '/');
      } else if (nativeExtension.test(entry.name)) {
        const name = entry.name.toLowerCase();
        if (relativeDirectory || !(expected.has(name) || name === 'uninstall.exe')) {
          throw new Error(`unexpected_binary: ${relative}`);
        }
        const binary = payload.find((binary) => binary.toLowerCase() === name);
        if (binary === undefined) continue;
        if (observed[binary] !== undefined) throw new Error(`duplicate_binary: ${relative}`);
        const digest = createHash('sha256').update(readFileSync(path)).digest('hex');
        if (expectedHashes[binary] !== digest) throw new Error(`binary_digest_mismatch: ${relative}`);
        observed[binary] = digest;
      }
    }
  }
  visit(root);
  for (const binary of payload) {
    if (observed[binary] === undefined) throw new Error(`binary_missing: ${binary}`);
  }
  return observed;
}

export function verifyEmbeddedWintun(core, driver) {
  if (driver.length === 0 || !core.includes(driver)) {
    throw new Error('wintun_driver_mismatch');
  }
}

const goExecutable = /^(?:go|gomobile)(?:\.(?:exe|cmd|bat|ps1))?$/i;

export function selectWindowsBuildTrace(starts, rootPid, parentPid) {
  const roots = starts.filter((event) => event.pid === rootPid && event.parentPid === parentPid);
  if (roots.length !== 1) throw new Error('build_root_missing_or_ambiguous');
  const sequences = new Set();
  const children = new Map();
  for (const event of starts) {
    if (!/^[1-9]\d*$/.test(event.processSequence) || !/^\d+$/.test(event.parentSequence) ||
        sequences.has(event.processSequence)) throw new Error('invalid_process_sequence');
    sequences.add(event.processSequence);
    const siblings = children.get(event.parentSequence) ?? [];
    siblings.push(event);
    children.set(event.parentSequence, siblings);
  }
  const pending = [roots[0]];
  const records = [];
  while (pending.length) {
    const { executable, processSequence, parentSequence, pid } = pending.pop();
    if (!sequences.delete(processSequence)) throw new Error('process_sequence_cycle');
    records.push({ executable, args: [], processSequence, parentSequence, pid });
    for (const child of children.get(processSequence) ?? []) pending.push(child);
  }
  return records;
}

export function verifyBuildTrace(processes) {
  if (!Array.isArray(processes) || processes.length === 0) throw new Error('build_trace_missing');
  for (const process of processes) {
    const { executable, args } = process ?? {};
    if (typeof executable !== 'string' || executable.trim() === '' ||
        !Array.isArray(args) || !args.every((arg) => typeof arg === 'string')) {
      throw new Error('invalid_process_trace');
    }
    if (goExecutable.test(executable.split(/[\\/]/).at(-1))) throw new Error('go_detected');
  }
}
