import { useLayoutEffect, useRef, useState } from 'react';

import { contractError, newRequestId, type AppClient } from '../api/bridge';
import type { EditorDocumentId, ProfileDetail } from '../api/generated';
import { isEditorDocumentId } from '../api/generated.validators';
import { errorMessage } from '../shell/errors';
import type { ProfileDiffReply, ProfileDiffRequest, ProfilePatch } from './profile-edit';

const CHUNK_UTF16_UNITS = 4 * 1024 * 1024;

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

function createProfileDiff(seed: string) {
  let worker: Worker | undefined;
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

  return {
    async change(text: string): Promise<ProfilePatch> {
      let target = worker;
      if (!target) {
        const opened = new Worker(new URL('./profile-edit.worker.ts', import.meta.url), { type: 'module' });
        target = worker = opened;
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
      }
      const reply = await transfer(target, 'change', text);
      if (reply.kind !== 'patch') throw contractError('validation_failed');
      return reply.patch;
    },
    commit(text: string) {
      seed = text;
      worker?.postMessage({ kind: 'commit' } satisfies ProfileDiffRequest);
    },
    dispose() {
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

export function useProfileDocument({
  client, detail, enabled, subscriber,
}: { client: AppClient; detail: ProfileDetail; enabled: boolean; subscriber: number }) {
  const textarea = useRef<HTMLTextAreaElement>(null);
  const lifetime = useRef<EditorLifetime>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [ready, setReady] = useState(false);
  const [feedback, setFeedback] = useState<Feedback>();
  const { id, draftRevision } = detail.summary;
  const seed = detail.draft.content;

  useLayoutEffect(() => {
    setReady(false);
    setFeedback(undefined);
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

  function changed(value: string) {
    const editor = lifetime.current;
    if (!editor) return;
    editor.latest = value;
    cancelMatch();
    setFeedback(undefined);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      void synchronize(editor).catch((reason: unknown) => {
        if (!editor.disposed) setFeedback({ kind: 'error', message: errorMessage(reason) });
      });
    }, 40);
  }

  function cancelMatch() {
    if (lifetime.current) lifetime.current.generation++;
  }

  async function findBracket() {
    const element = textarea.current;
    const editor = lifetime.current;
    if (!element || !editor || !ready) return;
    const { selectionStart, selectionEnd, value } = element;
    editor.latest = value;
    const generation = ++editor.generation;
    const stillCurrent = () => !editor.disposed && editor.generation === generation
      && element.selectionStart === selectionStart && element.selectionEnd === selectionEnd;
    const atCursor = value[selectionStart];
    const beforeCursor = value[selectionStart - 1];
    const offset = atCursor && '{}[]()'.includes(atCursor) ? selectionStart
      : beforeCursor && '{}[]()'.includes(beforeCursor) ? selectionStart - 1 : selectionStart;

    setFeedback(undefined);
    try {
      await synchronize(editor);
      if (!stillCurrent()) return;
      const result = await client.read({
        kind: 'editor', query: {
          kind: 'matchingBracket', document: editor.document, version: editor.version, generation, offset,
        },
      });
      if (!stillCurrent() || result.kind !== 'editor' || result.reply.kind !== 'matchingBracket'
        || element.value !== value) return;
      const matched = result.reply.offset;
      if (matched === null) {
        setFeedback({ kind: 'status', message: '未找到匹配括号' });
        return;
      }
      element.focus({ preventScroll: true });
      element.setSelectionRange(matched, matched + 1);
    } catch (reason) {
      if (stillCurrent() && element.value === value) setFeedback({ kind: 'error', message: errorMessage(reason) });
    }
  }

  return { textarea, ready, feedback, changed, cancelMatch, findBracket };
}
