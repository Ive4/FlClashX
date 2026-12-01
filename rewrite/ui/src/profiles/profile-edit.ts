export type ProfilePatch = { start: number; end: number; text: string };

export type ProfileLineWindow = { firstLine: number; offsets: number[] };

export type ProfileDiffRequest = { kind: 'chunk'; text: string } | { kind: 'seed' | 'change' | 'commit' }
  | { kind: 'lineWindow'; offset: number };
export type ProfileDiffReply = { kind: 'ack' } | { kind: 'patch'; patch: ProfilePatch }
  | ({ kind: 'lineWindow' } & ProfileLineWindow);

// Matches the word ranges used by the Rust editor index.
const wordCharacters = '[0-9A-Z_a-z\\u0590-\\u05FF\\u0600-\\u06FF\\u08A0-\\u08FF\\u3040-\\u30FF\\u3400-\\u4DBF\\u4E00-\\u9FFF\\uAC00-\\uD7AF\\uF900-\\uFAFF]';
const wordBefore = new RegExp(`${wordCharacters}+$`, 'u');
const wordAfter = new RegExp(`^${wordCharacters}+`, 'u');
const maximumWordBytes = 256;

export function completionAt(text: string, caret: number) {
  const head = text.slice(Math.max(0, caret - maximumWordBytes - 1), caret);
  const prefix = head.match(wordBefore)?.[0];
  if (!prefix || !head.endsWith(prefix) || /^[0-9]/u.test(prefix)
    || new TextEncoder().encode(prefix).length > maximumWordBytes) return undefined;
  const suffix = text.slice(caret, caret + maximumWordBytes + 1).match(wordAfter)?.[0] ?? '';
  if (new TextEncoder().encode(prefix + suffix).length > maximumWordBytes) return undefined;
  return { prefix, start: caret - prefix.length, end: caret + suffix.length };
}

export function wellFormedProfileText(text: string): string {
  if (typeof text.toWellFormed === 'function') return text.toWellFormed();
  return text.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]|[\uD800-\uDFFF]/g, (scalar) =>
    scalar.length === 1 ? '\uFFFD' : scalar,
  );
}
