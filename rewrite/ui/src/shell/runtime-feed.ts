import { useCallback, useEffect, useRef, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type { AppSnapshot, TrafficSummary } from '../api/generated';
import { followRuntime } from '../api/runtime';

export type RuntimeFeed = {
  kind: 'loading' | 'live' | 'offline';
  snapshot: AppSnapshot | null;
  samples: TrafficSummary[];
  readGeneration: number;
};

const initialFeed: RuntimeFeed = { kind: 'loading', snapshot: null, samples: [], readGeneration: -1 };

function publish(previous: RuntimeFeed, snapshot: AppSnapshot, readGeneration: number): RuntimeFeed {
  const last = previous.snapshot;
  const sameRun = last?.cursor.sessionId === snapshot.cursor.sessionId
    && last.state.config.runningRevision === snapshot.state.config.runningRevision;
  let samples = sameRun ? previous.samples : [];
  if (snapshot.state.core.status !== 'ready') {
    samples = [];
  } else if (!samples.length || last?.state.core.traffic !== snapshot.state.core.traffic) {
    samples = [...samples.slice(-19), snapshot.state.core.traffic];
  }
  return { kind: 'live', snapshot, samples, readGeneration };
}

export function useRuntimeFeed(client: AppClient, invalidEvents?: EventTarget) {
  const [feed, setFeed] = useState(initialFeed);
  const latest = useRef(initialFeed);
  const [attempt, setAttempt] = useState(0);
  const requested = useRef(0);
  const retry = useCallback(() => {
    const generation = ++requested.current;
    setAttempt(generation);
    return generation;
  }, []);
  const getLiveSnapshot = useCallback(() => {
    const current = latest.current;
    return current.kind === 'live' ? current.snapshot : null;
  }, []);

  useEffect(() => {
    const lifetime = new AbortController();
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let frame = 0;

    function lost() {
      if (lifetime.signal.aborted) return;
      lifetime.abort();
      cancelAnimationFrame(frame);
      latest.current = { ...latest.current, kind: 'offline' };
      setFeed(latest.current);
      retryTimer = setTimeout(retry, 4_000);
    }

    invalidEvents?.addEventListener('invalid', lost);
    void followRuntime(client, (snapshot) => {
      if (lifetime.signal.aborted) return;
      latest.current = publish(latest.current, snapshot, attempt);
      if (!frame) {
        frame = requestAnimationFrame(() => {
          frame = 0;
          setFeed(latest.current);
        });
      }
    }, lost, lifetime.signal).catch(lost);

    return () => {
      lifetime.abort();
      clearTimeout(retryTimer);
      cancelAnimationFrame(frame);
      invalidEvents?.removeEventListener('invalid', lost);
    };
  }, [client, invalidEvents, attempt, retry]);

  return { feed, retry, getLiveSnapshot };
}
