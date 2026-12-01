import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const windowsBinaries = ['flclash-tauri.exe', 'FlClashCore.exe'];
const windowsExecutables = new Set([...windowsBinaries.map((name) => name.toLowerCase()), 'uninstall.exe']);
const nativeExtension = /\.(exe|dll|so|dylib|sys|ocx|node|com)$/i;

export function verifyWindowsPayload(root, expectedHashes) {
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
        if (relativeDirectory || !windowsExecutables.has(entry.name.toLowerCase())) {
          throw new Error(`unexpected_binary: ${relative}`);
        }
        const binary = windowsBinaries.find((name) => name.toLowerCase() === entry.name.toLowerCase());
        if (binary === undefined) continue;
        if (observed[binary] !== undefined) throw new Error(`duplicate_binary: ${relative}`);
        const digest = createHash('sha256').update(readFileSync(path)).digest('hex');
        if (expectedHashes[binary] !== digest) throw new Error(`binary_digest_mismatch: ${relative}`);
        observed[binary] = digest;
      }
    }
  }
  visit(root);
  for (const binary of windowsBinaries) {
    if (observed[binary] === undefined) throw new Error(`binary_missing: ${binary}`);
  }
  return observed;
}

const goExecutable = /^(?:go|gomobile)(?:\.(?:exe|cmd|bat|ps1))?$/i;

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
