import { useLayoutEffect, useRef, useState } from 'react';

import { contractError, newRequestId, type AppClient } from '../api/bridge';
import type { EditorDocumentId, EditorQuery, ProfileDetail } from '../api/generated';
import { isEditorDocumentId } from '../api/generated.validators';
import { errorMessage } from '../shell/errors';
import {
  completionAt, wellFormedProfileText, type ProfileDiffReply, type ProfileDiffRequest, type ProfileLineWindow,
  type ProfilePatch,
} from './profile-edit';

const CHUNK_UTF16_UNITS = 4 * 1024 * 1024;
const PREVIEW_LINE_LIMIT = 160;

type EditorLifetime = {
  client: AppClient;
  document: EditorDocumentId;
  opened: Promise<void>;
  disposed: boolean;
  mirrored: string;
  latest: string;
  diff: ReturnType<typeof createProfileDiff>;
  version: number;
  generation: number;
  syncing: Promise<void> | undefined;
};

type Feedback = { kind: 'error' | 'status'; message: string };
type Block = { startLine: number; endLine: number; offset: number; indentLevel: number };
type IndexOptions = { current: () => boolean } & (
  | { kind: 'words'; options: string[]; start: number; end: number }
  | { kind: 'blocks'; options: Block[]; lines: ProfileLineWindow }
);
type FoldPreview = Pick<Block, 'startLine' | 'endLine'> & { head: string; tail: string };

function previewLine(value: string, offset: number): string {
  const excerpt = value.slice(offset, offset + PREVIEW_LINE_LIMIT + 1);
  const newline = excerpt.indexOf('\n');
  if (newline !== -1) return excerpt.slice(0, newline);
  return excerpt.length <= PREVIEW_LINE_LIMIT ? excerpt
    : `${wellFormedProfileText(excerpt.slice(0, PREVIEW_LINE_LIMIT))}…`;
}

function createProfileDiff(seed: string) {
  let worker: Worker | undefined;
  let disposed = false;
  let queue: Promise<void> = Promise.resolve();
  let pending: { resolve: (reply: ProfileDiffReply) => void; reject: (reason: unknown) => void } | undefined;

  function stop(reason: unknown) {
    worker?.terminate();
    worker = undefined;
    pending?.reject(reason);
    pending = undefined;
  }

  function exchange(target: Worker, message: ProfileDiffRequest): Promise<ProfileDiffReply> {
    if (worker !== target) return Promise.reject(contractError('stale_session'));
    return new Promise((resolve, reject) => {
      pending = { resolve, reject };
      try {
        target.postMessage(message);
      } catch (reason) {
        stop(reason);
      }
    });
  }

  async function transfer(target: Worker, kind: 'seed' | 'change', text: string) {
    for (let offset = 0; offset < text.length; offset += CHUNK_UTF16_UNITS) {
      await exchange(target, { kind: 'chunk', text: text.slice(offset, offset + CHUNK_UTF16_UNITS) });
    }
    return exchange(target, { kind });
  }

  async function startWorker() {
    if (disposed) throw contractError('stale_session');
    if (worker) return worker;
    const opened = new Worker(new URL('./profile-edit.worker.ts', import.meta.url), { type: 'module' });
    worker = opened;
    opened.onmessage = ({ data }: MessageEvent<ProfileDiffReply>) => {
      if (worker !== opened) return;
      pending?.resolve(data);
      pending = undefined;
    };
    const failed = () => {
      if (worker === opened) stop(contractError('unsupported_config'));
    };
    opened.onerror = failed;
    opened.onmessageerror = failed;
    await transfer(opened, 'seed', seed);
    return opened;
  }

  function run<T>(operation: () => Promise<T>): Promise<T> {
    const result = queue.then(operation);
    queue = result.then(() => {}, () => {});
    return result;
  }

  return {
    change(text: string): Promise<ProfilePatch> {
      return run(async () => {
        const reply = await transfer(await startWorker(), 'change', text);
        if (reply.kind !== 'patch') throw contractError('validation_failed');
        return reply.patch;
      });
    },
    lineWindow(offset: number) {
      return run(async () => {
        const reply = await exchange(await startWorker(), { kind: 'lineWindow', offset });
        if (reply.kind !== 'lineWindow') throw contractError('validation_failed');
        return reply;
      });
    },
    commit(text: string) {
      seed = text;
      worker?.postMessage({ kind: 'commit' } satisfies ProfileDiffRequest);
    },
    dispose() {
      disposed = true;
      stop(contractError('stale_session'));
    },
  };
}

function synchronize(editor: EditorLifetime): Promise<void> {
  editor.syncing ??= (async () => {
    await editor.opened;
    while (!editor.disposed && editor.mirrored !== editor.latest) {
      const next = editor.latest;
      const patch = await editor.diff.change(next);
      if (editor.disposed) return;
      const reply = await editor.client.write({
        requestId: newRequestId(),
        action: { kind: 'editor', action: {
          kind: 'replace', document: editor.document, version: editor.version,
          ...patch,
        } },
      });
      if (reply.kind !== 'editor' || reply.reply.kind !== 'replaced') throw contractError('validation_failed');
      editor.version = reply.reply.version;
      editor.mirrored = next;
      editor.diff.commit(next);
    }
  })().finally(() => { editor.syncing = undefined; });
  return editor.syncing;
}

async function readIndex(client: AppClient, query: EditorQuery) {
  const result = await client.read({ kind: 'editor', query });
  if (result.kind !== 'editor') return undefined;
  const reply = result.reply;
  return reply.kind === query.kind && reply.document === query.document
    && reply.version === query.version && reply.generation === query.generation ? reply : undefined;
}

export function useProfileDocument({
  client, detail, enabled, subscriber,
}: { client: AppClient; detail: ProfileDetail; enabled: boolean; subscriber: number }) {
  const textarea = useRef<HTMLTextAreaElement>(null);
  const lifetime = useRef<EditorLifetime>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [ready, setReady] = useState(false);
  const [feedback, setFeedback] = useState<Feedback>();
  const [index, setIndex] = useState<IndexOptions>();
  const [fold, setFold] = useState<FoldPreview>();
  const expandButton = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  const { id, draftRevision } = detail.summary;
  const seed = detail.draft.content;

  useLayoutEffect(() => {
    setReady(false);
    setFeedback(undefined);
    setIndex(undefined);
    setFold(undefined);
    if (!enabled) return;
    const requestId = newRequestId();
    if (!isEditorDocumentId(requestId)) return;
    const editor: EditorLifetime = {
      client, document: requestId, disposed: false, mirrored: seed,
      latest: textarea.current?.value ?? seed, diff: createProfileDiff(seed),
      version: 0, generation: 0, syncing: undefined,
      opened: client.write({
        requestId,
        action: { kind: 'editor', action: { kind: 'open', id, expected: draftRevision } },
      }).then(() => undefined),
    };
    lifetime.current = editor;
    void synchronize(editor).then(() => {
      if (!editor.disposed) setReady(true);
    }).catch((reason: unknown) => {
      if (!editor.disposed) setFeedback({ kind: 'error', message: errorMessage(reason) });
    });
    return () => {
      editor.disposed = true;
      editor.diff.dispose();
      lifetime.current = null;
      clearTimeout(timer.current);
      void client.write({
        requestId: newRequestId(),
        action: { kind: 'editor', action: { kind: 'release', document: editor.document } },
      }).catch(() => {});
    };
  }, [client, enabled, id, draftRevision, seed, subscriber]);

  useLayoutEffect(() => {
    if (fold) expandButton.current?.focus();
    else if (restoreFocus.current) {
      restoreFocus.current = false;
      textarea.current?.focus({ preventScroll: true });
    }
  }, [fold]);

  function changed(value: string) {
    const editor = lifetime.current;
    if (!editor) return;
    editor.latest = value;
    cancelQuery();
    setFeedback(undefined);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      void synchronize(editor).catch((reason: unknown) => {
        if (!editor.disposed) setFeedback({ kind: 'error', message: errorMessage(reason) });
      });
    }, 40);
  }

  function cancelQuery() {
    if (lifetime.current) lifetime.current.generation++;
    setIndex(undefined);
  }

  async function queryIndex(kind: 'matchingBracket' | 'wordCompletions' | 'folds') {
    const element = textarea.current;
    const editor = lifetime.current;
    if (!element || !editor || !ready) return;
    const { selectionStart, selectionEnd, value } = element;
    editor.latest = value;
    const generation = ++editor.generation;
    const matchesCaret = () => !editor.disposed && editor.generation === generation && element.value === value
      && element.selectionStart === selectionStart && element.selectionEnd === selectionEnd;

    setIndex(undefined);
    setFeedback(undefined);
    const word = kind === 'wordCompletions' && selectionStart === selectionEnd
      ? completionAt(value, selectionStart) : undefined;
    if (kind === 'wordCompletions' && !word) {
      setFeedback({ kind: 'status', message: '光标前没有可补全的词' });
      return;
    }
    try {
      await synchronize(editor);
      if (!matchesCaret()) return;
      const stamp = { document: editor.document, version: editor.version, generation };
      const current = () => matchesCaret() && editor.version === stamp.version;
      const lines = kind === 'folds' ? await editor.diff.lineWindow(selectionStart) : undefined;
      if (!current()) return;
      let query: EditorQuery;
      if (lines) {
        query = { kind: 'folds', ...stamp, firstLine: lines.firstLine, lineCount: lines.offsets.length, tabSize: 2 };
      } else if (word) {
        query = { kind: 'wordCompletions', ...stamp, prefix: word.prefix };
      } else {
        const atCursor = value[selectionStart];
        const beforeCursor = value[selectionStart - 1];
        const offset = atCursor && '{}[]()'.includes(atCursor) ? selectionStart
          : beforeCursor && '{}[]()'.includes(beforeCursor) ? selectionStart - 1 : selectionStart;
        query = { kind: 'matchingBracket', ...stamp, offset };
      }
      const reply = await readIndex(client, query);
      if (!reply || !current()) return;
      if (reply.kind === 'wordCompletions' && word) {
        const options = reply.words.filter((item) => item !== word.prefix && item.startsWith(word.prefix)).slice(0, 12);
        if (options.length) setIndex({ kind: 'words', options, current, start: word.start, end: word.end });
        else setFeedback({ kind: 'status', message: '没有可补全的词' });
      } else if (reply.kind === 'folds' && query.kind === 'folds' && lines) {
        const guideReply = reply.folds.length
          ? await readIndex(client, { ...query, kind: 'guides' }).catch(() => undefined) : undefined;
        if (!current()) return;
        const levels = new Map(guideReply?.kind === 'guides'
          ? guideReply.guides.map((guide) => [guide.startLine, guide.indentLevel]) : []);
        const options = reply.folds.flatMap(({ startLine, endLine }) => {
          const offset = lines.offsets[startLine - lines.firstLine];
          return offset === undefined ? [] : [{ startLine, endLine, offset, indentLevel: levels.get(startLine) ?? 0 }];
        });
        if (options.length) setIndex({ kind: 'blocks', options, current, lines });
        else setFeedback({ kind: 'status', message: '光标附近没有结构区块' });
      } else if (reply.kind === 'matchingBracket') {
        if (reply.offset === null) setFeedback({ kind: 'status', message: '未找到匹配括号' });
        else {
          element.focus({ preventScroll: true });
          element.setSelectionRange(reply.offset, reply.offset + 1);
        }
      }
    } catch (reason) {
      if (matchesCaret()) setFeedback({ kind: 'error', message: errorMessage(reason) });
    }
  }

  async function sameAsOpen(text: string): Promise<boolean> {
    const editor = lifetime.current;
    if (!editor || !ready) return false;
    editor.latest = text;
    const generation = ++editor.generation;
    const current = () => !editor.disposed && editor.generation === generation && editor.latest === text;
    try {
      await synchronize(editor);
      if (!current()) return false;
      const { document, version } = editor;
      const reply = await readIndex(client, { kind: 'sameText', document, version, generation, start: 0, end: 0, text: '' });
      return current() && editor.version === version && reply?.kind === 'sameText' && reply.same;
    } catch {
      return false;
    }
  }

  function insertWord(word: string): boolean {
    const element = textarea.current;
    if (!element || index?.kind !== 'words' || !index.current() || !index.options.includes(word)) return false;
    element.focus({ preventScroll: true });
    element.setRangeText(word, index.start, index.end, 'end');
    changed(element.value);
    return true;
  }

  function jumpToBlock(offset: number) {
    const element = textarea.current;
    if (!element || index?.kind !== 'blocks' || !index.current()) return;
    element.focus({ preventScroll: true });
    element.setSelectionRange(offset, offset);
    cancelQuery();
  }

  function foldBlock({ startLine, endLine }: Block) {
    const element = textarea.current;
    if (!element || index?.kind !== 'blocks' || !index.current()) return;
    const { firstLine, offsets } = index.lines;
    const source = element.value;
    const head = offsets.slice(0, startLine - firstLine + 1).map((offset) => previewLine(source, offset));
    const tail = offsets.slice(endLine - firstLine + 1).map((offset) => previewLine(source, offset));
    setFold({ startLine, endLine, head: head.join('\n'), tail: tail.join('\n') });
    cancelQuery();
  }

  function expandBlock() {
    restoreFocus.current = true;
    setFold(undefined);
  }

  function checkSelection() {
    if (index && !index.current()) cancelQuery();
  }

  return {
    textarea, ready, feedback, index, fold, expandButton, changed, cancelQuery, checkSelection, queryIndex,
    insertWord, jumpToBlock, foldBlock, expandBlock, sameAsOpen,
  };
}
