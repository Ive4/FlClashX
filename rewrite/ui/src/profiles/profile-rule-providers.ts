export const behaviors = ['domain', 'ipcidr', 'classical'] as const;
export const formats = ['auto', 'yaml', 'text', 'mrs'] as const;
export type ProviderBehavior = typeof behaviors[number];
export type ProviderFormat = typeof formats[number];
type ProviderSource =
  | { kind: 'http'; behavior: ProviderBehavior; format: ProviderFormat; url: string; interval: string; proxy: string }
  | { kind: 'inline'; behavior: ProviderBehavior; payload: string }
  | { kind: 'file'; path: string };
export type RuleProviderDraft = { name: string; source: ProviderSource };
export type RuleProviderEntry = { name: string; source: ProviderSource | { kind: 'unsupported' } };
export type RuleProviderRequest = { kind: 'open'; content: string }
  | { kind: 'save'; original: string | null; draft: RuleProviderDraft }
  | { kind: 'remove'; name: string };
export type RuleProviderReply = { kind: 'opened'; providers: RuleProviderEntry[] }
  | { kind: 'saved'; content: string }
  | { kind: 'error'; message: string };

export function isProviderBehavior(value: unknown): value is ProviderBehavior {
  return behaviors.some((behavior) => behavior === value);
}

export function isProviderFormat(value: unknown): value is ProviderFormat {
  return formats.some((format) => format === value);
}

export function newProvider(kind: ProviderSource['kind']): ProviderSource {
  switch (kind) {
    case 'http': return { kind, behavior: 'domain', format: 'auto', url: '', interval: '86400', proxy: '' };
    case 'file': return { kind, path: '' };
    case 'inline': return { kind, behavior: 'domain', payload: '' };
  }
}
