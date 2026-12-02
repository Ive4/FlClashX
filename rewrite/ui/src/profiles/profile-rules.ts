export const ruleTypes = [
  'DOMAIN', 'DOMAIN-SUFFIX', 'DOMAIN-KEYWORD', 'DOMAIN-REGEX', 'DOMAIN-WILDCARD', 'GEOSITE',
  'IP-CIDR', 'IP-CIDR6', 'IP-SUFFIX', 'IP-ASN', 'GEOIP', 'SRC-IP-CIDR', 'SRC-IP-ASN', 'SRC-IP-SUFFIX', 'SRC-GEOIP',
  'DST-PORT', 'SRC-PORT', 'IN-PORT', 'IN-TYPE', 'IN-USER', 'IN-NAME', 'NETWORK', 'DSCP', 'UID',
  'PROCESS-PATH', 'PROCESS-PATH-REGEX', 'PROCESS-NAME', 'PROCESS-NAME-REGEX',
  'RULE-SET', 'AND', 'OR', 'NOT', 'SUB-RULE', 'MATCH',
];

const compound = new Set(['AND', 'OR', 'NOT', 'SUB-RULE', 'DOMAIN-REGEX', 'PROCESS-PATH-REGEX', 'PROCESS-NAME-REGEX']);
export const flagTypes = new Set(['GEOIP', 'IP-ASN', 'IP-CIDR', 'IP-CIDR6', 'IP-SUFFIX', 'RULE-SET']);

export type RuleFields = { type: string; match: string; target: string; flags: string[] };
export type RuleDraft = { key: number; original: number | null; text: string };
export type RuleBlock = { name: string; rules: RuleDraft[] };
export type RuleDocument = { rules: RuleDraft[]; targets: string[]; providers: string[]; blocks: RuleBlock[] };

export function ruleTargetIndex(type: string, count: number) {
  return type === 'MATCH' ? 1 : compound.has(type) ? count - 1 : 2;
}

export function parseRule(text: string): RuleFields {
  const parts = text.split(',');
  const type = (parts[0] ?? '').trim().toUpperCase();
  const target = ruleTargetIndex(type, parts.length);
  return {
    type, match: parts.slice(1, target).join(',').trim(), target: target > 0 ? (parts[target] ?? '').trim() : '',
    flags: target > 0 ? parts.slice(target + 1).map((flag) => flag.trim()) : [],
  };
}

export function formatRule({ type, match, target, flags }: RuleFields) {
  return (type === 'MATCH' || type === 'SUB-RULE' ? [type, target] : [type, match, target, ...flags]).join(',');
}

export type RuleChange = { kind: 'save'; rules: RuleDraft[] }
  | { kind: 'saveBlock'; original: string | null; name: string; rules: RuleDraft[] }
  | { kind: 'removeBlock'; name: string };
export type RuleWorkerRequest = { kind: 'open'; content: string } | RuleChange;
export type RuleWorkerReply = { kind: 'opened'; document: RuleDocument } | { kind: 'saved'; content: string }
  | { kind: 'error'; message: string };
