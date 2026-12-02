export const builtinMembers = ['DIRECT', 'REJECT', 'REJECT-DROP', 'COMPATIBLE', 'PASS', 'PASS-RULE'];

export const groupTypes = [
  { value: 'select', label: '手动选择' },
  { value: 'url-test', label: '延迟优选' },
  { value: 'fallback', label: '故障转移' },
  { value: 'load-balance', label: '负载均衡' },
];

export type ProxyGroupDraft = {
  key: number;
  original: number | null;
  name: string;
  type: string;
  members: string[];
  providers: string[];
};

export type GroupDocument = { groups: ProxyGroupDraft[]; nodes: string[]; providers: string[] };

export type GroupWorkerRequest = { kind: 'open'; content: string } | { kind: 'save'; groups: ProxyGroupDraft[] };
export type GroupWorkerReply = { kind: 'opened'; document: GroupDocument } | { kind: 'saved'; content: string }
  | { kind: 'error'; message: string };
