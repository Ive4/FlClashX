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
  | { kind: 'pending' | 'accepted'; operation: Operation }
  | { kind: 'error'; operation: Operation; message: string };

const failedAction = { start: '连接请求失败', stop: '停止请求失败', permission: '授权请求失败' };

function hasTransition(operation: Operation, snapshot: AppSnapshot) {
  if (operation.kind === 'permission'
    || BigInt(snapshot.cursor.sequence) <= BigInt(operation.before.sequence)) return false;
  const phase = snapshot.state.phase.kind;
  if (phase === operation.phase) return false;
  return operation.kind === 'start'
    ? phase === 'starting' || phase === 'awaitingPermission' || phase === 'running' || phase === 'failed'
    : (phase === 'stopped' || phase === 'suspended') && !connectionState(snapshot).active;
}

export function useConnection(client: AppClient, {
  snapshot, getLiveSnapshot, refresh,
}: {
  snapshot: AppSnapshot | null;
  getLiveSnapshot: () => AppSnapshot | null;
  refresh: () => void;
}) {
  const [submission, setSubmission] = useState<Submission | null>(null);
  const latest = useRef<Operation | null>(null);
  const current = submission && snapshot?.cursor.sessionId === submission.operation.before.sessionId
    ? submission
    : null;
  const transitioned = !!snapshot && !!current && current.kind !== 'error' && hasTransition(current.operation, snapshot);

  useEffect(() => {
    const alreadyStopped = current?.kind === 'accepted' && current.operation.kind === 'stop'
      && snapshot?.state.phase.kind === 'stopped' && !connectionState(snapshot).active
      && getLiveSnapshot() === snapshot;
    if (transitioned || alreadyStopped) {
      setSubmission((stored) => stored === current ? null : stored);
    }
  }, [current, getLiveSnapshot, snapshot, transitioned]);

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
          setSubmission((stored) => stored?.operation === operation ? { kind: 'accepted', operation } : stored);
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
