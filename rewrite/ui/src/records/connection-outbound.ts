import type { RecordRow } from '../api/generated';

export function outboundLabel(row: Extract<RecordRow, { kind: 'connection' }>): string {
  const name = row.chains?.[0]?.name ?? row.node?.name;
  if (name === 'DIRECT') return '直连';
  if (name === 'REJECT' || name === 'REJECT-DROP') return '拒绝';
  return name ?? '出口未知';
}
