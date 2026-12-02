import type { ByteCount } from '../api/generated';

const units = ['EB', 'PB', 'TB', 'GB', 'MB', 'KB', 'B'];

export function byteLabel(count: ByteCount) {
  const byteCount = BigInt(count);
  for (const [index, unit] of units.entries()) {
    const scale = 1000n ** BigInt(units.length - 1 - index);
    if (byteCount < scale && scale !== 1n) continue;
    const tenths = (byteCount * 10n + scale / 2n) / scale;
    const fraction = tenths % 10n;
    return `${tenths / 10n}${fraction ? `.${fraction}` : ''} ${unit}`;
  }
  return '0 B';
}
