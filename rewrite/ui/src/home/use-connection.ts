import { useEffect, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { AppSnapshot, EventCursor, PermissionCapability, RuntimePhase, WriteAction } from '../api/generated';
import { errorMessage } from '../shell/errors';
import { connectionState } from './connection-state';

type Operation = {
  kind: 'start' | 'stop' | 'permission';
  before: EventCursor;
  phase: RuntimePhase['kind'];
};
type Submission =
  | { kind: 'pending'; operation: Operation }
  | { kind: 'accepted'; operation: Operation; stopRead: number | null }
  | { kind: 'error'; operation: Operation; message: string };

const failedAction = { start: '连接请求失败', stop: '停止请求失败', permission: '授权请求失败' };

function hasTransition(submission: Submission, snapshot: AppSnapshot, readGeneration: number) {
  if (submission.kind === 'error') return false;
  const { operation } = submission;
  const phase = snapshot.state.phase.kind;
  const sequence = BigInt(snapshot.cursor.sequence);
  const before = BigInt(operation.before.sequence);
  if (operation.kind === 'stop') {
    return submission.kind === 'accepted' && submission.stopRead !== null
      && readGeneration >= submission.stopRead && sequence >= before
      && (phase === 'stopped' || phase === 'suspended') && !connectionState(snapshot).active;
  }
  return operation.kind === 'start' && sequence > before && phase !== operation.phase
    && (phase === 'starting' || phase === 'awaitingPermission' || phase === 'running' || phase === 'failed');
}

export function useConnection(client: AppClient, {
  snapshot, readGeneration, getLiveSnapshot, refresh,
}: {
  snapshot: AppSnapshot | null;
  readGeneration: number;
  getLiveSnapshot: () => AppSnapshot | null;
  refresh: () => number;
}) {
  const [submission, setSubmission] = useState<Submission | null>(null);
  const latest = useRef<Operation | null>(null);
  const current = submission && snapshot?.cursor.sessionId === submission.operation.before.sessionId
    ? submission
    : null;
  const transitioned = !!snapshot && !!current && hasTransition(current, snapshot, readGeneration);

  useEffect(() => {
    if (transitioned) {
      setSubmission((stored) => stored === current ? null : stored);
    }
  }, [current, transitioned]);

  useEffect(() => {
    if (current?.kind !== 'accepted' || transitioned) return;
    const timer = setTimeout(refresh, 4_000);
    return () => clearTimeout(timer);
  }, [current, refresh, transitioned]);

  async function send(kind: Operation['kind'], action: WriteAction) {
    const live = getLiveSnapshot();
    if (!live || live.cursor.sessionId !== snapshot?.cursor.sessionId) return;
    const operation = { kind, before: live.cursor, phase: live.state.phase.kind };
    latest.current = operation;
    setSubmission({ kind: 'pending', operation });
    try {
      const reply = await client.write({ requestId: newRequestId(), action });
      if (latest.current !== operation) return;
      if (reply.kind === 'native' && reply.reply.kind === 'permission' && !reply.reply.granted) {
        setSubmission({ kind: 'error', operation, message: '权限被拒绝' });
        return;
      }
      if (reply.kind === 'runtime' && reply.reply.kind === 'host') {
        const { disposition } = reply.reply.receipt;
        if (disposition !== 'superseded') {
          const stopRead = kind === 'stop' ? refresh() : null;
          setSubmission((stored) => stored?.operation === operation ? { kind: 'accepted', operation, stopRead } : stored);
          return;
        }
      }
      setSubmission(null);
    } catch (error) {
      if (latest.current === operation) {
        setSubmission({ kind: 'error', operation, message: `${failedAction[kind]}：${errorMessage(error)}` });
      }
    }
  }

  return {
    pending: current && current.kind !== 'error' && !transitioned ? current.operation.kind : null,
    error: current?.kind === 'error' ? current.message : undefined,
    setRunning: (running: boolean) => send(
      running ? 'start' : 'stop',
      { kind: 'runtime', action: { kind: 'setConnection', running } },
    ),
    openPermission: (capability: PermissionCapability) => send(
      'permission',
      { kind: 'native', action: { kind: 'openPermission', capability } },
    ),
  };
}

export type ConnectionActions = ReturnType<typeof useConnection>;
