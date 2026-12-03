import { readFileSync } from 'node:fs';

const sha256 = /^[a-f\d]{64}$/i;
const pid = (value) => Number.isSafeInteger(value) && value > 0;
const oneCore = (value) => Array.isArray(value) && value.length === 1 && pid(value[0]);
const five = (value) => value === 5 || value === '5';
const positiveDuration = (value) => pid(value) || (typeof value === 'string' && /^[1-9]\d*$/.test(value));

function failures(receipt, expectedHash) {
  const issues = [];
  if (typeof receipt?.installerSha256 !== 'string' || receipt.installerSha256.toLowerCase() !== expectedHash ||
      receipt.exactInstalledPayload !== true || !/^\d+\.\d+\.\d+(\.\d+)?$/.test(receipt.windowsBuild ?? '')) {
    issues.push('package');
  }
  const resume = receipt?.windowsResume;
  if (receipt?.requestedS4 !== true || receipt.emulatorDiskSuspend !== true ||
      !pid(receipt.firstEmulatorPid) || !pid(receipt.secondEmulatorPid) ||
      receipt.firstEmulatorPid === receipt.secondEmulatorPid ||
      !Array.isArray(receipt.sleepEvents) ||
      !receipt.sleepEvents.some((entry) => entry?.phase === 1 && entry.event === 'SUSPEND_DISK') ||
      !five(resume?.TargetState) || !five(resume.EffectiveState) || !five(resume.WakeFromState) ||
      !Array.isArray(receipt.windowsHibernate) ||
      !receipt.windowsHibernate.some((entry) =>
        five(entry?.TargetState) && five(entry.EffectiveState) && positiveDuration(entry.HiberReadDuration))) {
    issues.push('native-s4');
  }
  if (receipt?.sameProbeAfterPowerCycle !== true || receipt.sameAppAfterWake !== true ||
      !oneCore(receipt.beforeCore) || !oneCore(receipt.afterCore)) {
    issues.push('core-ownership');
  }
  if (receipt?.beforeHttp !== 200 || receipt.afterHttp !== 200 ||
      receipt.explicitProxyBeforeAndAfter !== true || receipt.upstreamMatchesBeforeAndAfter !== true) {
    issues.push('forwarding');
  }
  if (receipt?.normalAppExit !== true || receipt.networkRestored !== true) {
    issues.push('cleanup');
  }
  if (receipt?.errors !== null && !(Array.isArray(receipt?.errors) && receipt.errors.length === 0)) {
    issues.push('reported-error');
  }
  return issues;
}

const [hash, ...paths] = process.argv.slice(2);
if (!sha256.test(hash ?? '') || paths.length === 0) {
  console.error('Usage: node verify-windows-s4.mjs <installer SHA-256> <receipt.json> [receipt.json ...]');
  process.exitCode = 2;
} else {
  for (const path of paths) {
    let issues;
    try {
      const receipt = JSON.parse(readFileSync(path, 'utf8').replace(/^\uFEFF/, ''));
      issues = receipt && typeof receipt === 'object' && !Array.isArray(receipt)
        ? failures(receipt, hash.toLowerCase())
        : ['invalid-receipt'];
    } catch {
      issues = ['unreadable-receipt'];
    }
    if (issues.length) {
      console.log('FAIL ' + path + ': ' + issues.join(', '));
      process.exitCode = 1;
    } else {
      console.log('PASS ' + path);
    }
  }
}
