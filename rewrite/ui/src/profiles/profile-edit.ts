export type ProfilePatch = { start: number; end: number; text: string };

export type ProfileDiffRequest = { kind: 'chunk'; text: string } | { kind: 'seed' | 'change' | 'commit' };
export type ProfileDiffReply = { kind: 'ack' } | { kind: 'patch'; patch: ProfilePatch };

export function wellFormedProfileText(text: string): string {
  if (typeof text.toWellFormed === 'function') return text.toWellFormed();
  return text.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]|[\uD800-\uDFFF]/g, (scalar) =>
    scalar.length === 1 ? '\uFFFD' : scalar,
  );
}
