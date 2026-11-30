import { useEffect, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { AppSnapshot, EventCursor, PermissionCapability, RuntimePhase, WriteAction } from '../api/generated';
import { errorMessage } from '../shell/errors';
import { connectionState } from './connection-state';

type Operation = {
  kind: 'start' | 'stop' | 'permission';
  before: EventCursor;
  phase: RuntimePhase;
};
type Submission =
  | { kind: 'pending' | 'accepted'; operation: Operation }
  | { kind: 'error'; operation: Operation; message: string };

const failedAction = { start: '连接请求失败', stop: '停止请求失败', permission: '授权请求失败' };

function hasTransition(operation: Operation, snapshot: AppSnapshot) {
  if (operation.kind === 'permission'
    || BigInt(snapshot.cursor.sequence) <= BigInt(operation.before.sequence)) return false;
  const { phase } = snapshot.state;
  if (phase === operation.phase) return false;
  if (phase.kind === 'failed') return true;
  return operation.kind === 'start'
    ? phase.kind === 'starting' || phase.kind === 'awaitingPermission' || phase.kind === 'running'
    : phase.kind === 'stopping' || phase.kind === 'stopped' || phase.kind === 'suspended';
}

export function useConnection(client: AppClient, snapshot: AppSnapshot | null, refresh: () => void) {
  const [submission, setSubmission] = useState<Submission | null>(null);
  const latest = useRef<Operation | null>(null);
  const current = submission && snapshot?.cursor.sessionId === submission.operation.before.sessionId
    ? submission
    : null;
  const transitioned = !!snapshot && !!current && current.kind !== 'error' && hasTransition(current.operation, snapshot);

  useEffect(() => {
    if (transitioned) setSubmission((stored) => stored === current ? null : stored);
  }, [current, transitioned]);

  useEffect(() => {
    if (current?.kind !== 'accepted' || transitioned) return;
    const timer = setTimeout(refresh, 4_000);
    return () => clearTimeout(timer);
  }, [current, refresh, transitioned]);

  async function send(kind: Operation['kind'], action: WriteAction) {
    if (!snapshot) return;
    const operation = { kind, before: snapshot.cursor, phase: snapshot.state.phase };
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
        const alreadyStopped = kind === 'stop' && operation.phase.kind === 'stopped' && !connectionState(snapshot).active;
        if (disposition !== 'superseded' && !alreadyStopped) {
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
