import { wellFormedProfileText, type ProfileDiffReply, type ProfileDiffRequest, type ProfilePatch } from './profile-edit';

function splitsPair(text: string, index: number): boolean {
  const next = text.charCodeAt(index);
  return next >= 0xdc00 && next <= 0xdfff;
}

function replacement(before: string, after: string): ProfilePatch {
  let start = 0;
  while (start < before.length && start < after.length && before[start] === after[start]) start++;
  if (splitsPair(before, start) || splitsPair(after, start)) start--;

  let end = before.length;
  let insertedEnd = after.length;
  while (end > start && insertedEnd > start && before[end - 1] === after[insertedEnd - 1]) {
    end--;
    insertedEnd--;
  }
  if (splitsPair(before, end) || splitsPair(after, insertedEnd)) {
    end++;
    insertedEnd++;
  }
  return { start, end, text: after.slice(start, insertedEnd) };
}

let previous = '';
let candidate = '';
const chunks: string[] = [];

function finishText() {
  const text = chunks.join('');
  chunks.length = 0;
  return text;
}

function reply(message: ProfileDiffReply) {
  globalThis.postMessage(message);
}

globalThis.onmessage = ({ data }: MessageEvent<ProfileDiffRequest>) => {
  switch (data.kind) {
    case 'chunk':
      chunks.push(data.text);
      reply({ kind: 'ack' });
      break;
    case 'seed':
      previous = wellFormedProfileText(finishText().replace(/\r\n?/g, '\n'));
      reply({ kind: 'ack' });
      break;
    case 'change':
      candidate = wellFormedProfileText(finishText());
      reply({ kind: 'patch', patch: replacement(previous, candidate) });
      break;
    case 'commit':
      previous = candidate;
      break;
  }
};
