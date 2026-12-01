import { contractError, parseSnapshot, type AppClient } from './bridge.ts';
import {
  BRIDGE_VERSION,
  type AppEvent,
  type AppSnapshot,
  type EventCursor,
  type RuntimeState,
  type SessionId,
} from './generated.ts';

export function cursorDecision(cursor: EventCursor, event: AppEvent): 'ignore' | 'apply' | 'resnapshot' {
  if (event.cursor.sessionId !== cursor.sessionId) return 'ignore';

  const current = BigInt(cursor.sequence);
  const next = BigInt(event.cursor.sequence);
  if (next <= current) return 'ignore';

  if (
    event.version !== BRIDGE_VERSION
    || event.previousSequence !== cursor.sequence
    || next !== current + 1n
  ) {
    return 'resnapshot';
  }
  return 'apply';
}

export function applyEvent(snapshot: AppSnapshot, event: AppEvent): AppSnapshot {
  const { delta } = event;
  const state: RuntimeState = { ...snapshot.state };
  switch (delta.kind) {
    case 'phase': state.phase = delta.phase; break;
    case 'applied':
      state.core = delta.core;
      state.config = delta.config;
      break;
    case 'takeover': state.takeover = delta.takeover; break;
    case 'traffic':
      if (delta.runningRevision === state.config.runningRevision) {
        state.core = { ...state.core, traffic: delta.traffic };
      }
      break;
    case 'update': state.update = delta.update; break;
    default: {
      const exhaustive: never = delta;
      return exhaustive;
    }
  }
  return { ...snapshot, cursor: event.cursor, state };
}

export async function followRuntime(
  client: AppClient,
  onSnapshot: (snapshot: AppSnapshot) => void,
  onError: (error: unknown) => void,
  signal?: AbortSignal,
): Promise<() => void> {
  const pending: AppEvent[] = [];
  const retiredSessions = new Set<SessionId>();
  let current: AppSnapshot | undefined;
  let draining = true;
  let closed = false;
  let unlisten: (() => void) | undefined;

  function enqueue(event: AppEvent) {
    if (closed) return;
    pending.push(event);
    if (current && !draining) {
      void drain().catch((error: unknown) => {
        if (closed) return;
        close();
        onError(error);
      });
    }
  }

  function close() {
    if (closed) return;
    closed = true;
    pending.length = 0;
    signal?.removeEventListener('abort', close);
    unlisten?.();
  }

  function publish(snapshot: AppSnapshot) {
    if (closed) return;
    current = snapshot;
    onSnapshot(snapshot);
  }

  async function resnapshot() {
    const snapshot = parseSnapshot(await client.snapshot());
    const session = snapshot.cursor.sessionId;
    if (closed || retiredSessions.has(session)) return;
    if (current) {
      if (current.cursor.sessionId !== session) {
        retiredSessions.add(current.cursor.sessionId);
      } else if (BigInt(snapshot.cursor.sequence) <= BigInt(current.cursor.sequence)) {
        return;
      }
    }
    publish(snapshot);
  }

  async function drain() {
    draining = true;
    try {
      while (pending.length > 0 && current && !closed) {
        const batch = pending.splice(0);
        for (const event of batch) {
          if (closed) return;
          const eventSession = event.cursor.sessionId;
          const newSession = eventSession !== current.cursor.sessionId && !retiredSessions.has(eventSession);
          if (newSession) {
            await resnapshot();
            if (closed) return;
          }
          if (cursorDecision(current.cursor, event) === 'resnapshot') {
            await resnapshot();
            if (closed) return;
          }
          switch (cursorDecision(current.cursor, event)) {
            case 'ignore': break;
            case 'apply': publish(applyEvent(current, event)); break;
            case 'resnapshot': throw contractError('stale_session', true);
          }
        }
      }
    } finally {
      draining = false;
    }
  }

  if (signal?.aborted) {
    close();
    return close;
  }
  signal?.addEventListener('abort', close, { once: true });
  try {
    const stop = await client.subscribe(enqueue);
    if (closed) {
      stop();
      return close;
    }
    unlisten = stop;
    await resnapshot();
    await drain();
    return close;
  } catch (error) {
    if (closed) return close;
    close();
    throw error;
  }
}
