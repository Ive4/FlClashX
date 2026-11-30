import { useCallback, useEffect, useRef, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type { AppSnapshot, TrafficSummary } from '../api/generated';
import { followRuntime } from '../api/runtime';

export type RuntimeFeed = {
  kind: 'loading' | 'live' | 'offline';
  snapshot: AppSnapshot | null;
  samples: TrafficSummary[];
};

const initialFeed: RuntimeFeed = { kind: 'loading', snapshot: null, samples: [] };

function publish(previous: RuntimeFeed, snapshot: AppSnapshot): RuntimeFeed {
  const last = previous.snapshot;
  const sameRun = last?.cursor.sessionId === snapshot.cursor.sessionId
    && last.state.config.runningRevision === snapshot.state.config.runningRevision;
  let samples = sameRun ? previous.samples : [];
  if (snapshot.state.core.status !== 'ready') {
    samples = [];
  } else if (!samples.length || last?.state.core.traffic !== snapshot.state.core.traffic) {
    samples = [...samples.slice(-19), snapshot.state.core.traffic];
  }
  return { kind: 'live', snapshot, samples };
}

export function useRuntimeFeed(client: AppClient, invalidEvents?: EventTarget) {
  const [feed, setFeed] = useState(initialFeed);
  const latest = useRef(initialFeed);
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => setAttempt((value) => value + 1), []);
  const getLiveSnapshot = useCallback(() => {
    const current = latest.current;
    return current.kind === 'live' ? current.snapshot : null;
  }, []);

  useEffect(() => {
    let cancelled = false;
    let failed = false;
    let close: (() => void) | undefined;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let frame = 0;

    function lost() {
      if (cancelled || failed) return;
      failed = true;
      close?.();
      cancelAnimationFrame(frame);
      latest.current = { ...latest.current, kind: 'offline' };
      setFeed(latest.current);
      retryTimer = setTimeout(() => setAttempt((value) => value + 1), 4_000);
    }

    invalidEvents?.addEventListener('invalid', lost);
    void followRuntime(client, (snapshot) => {
      if (cancelled || failed) return;
      latest.current = publish(latest.current, snapshot);
      if (!frame) {
        frame = requestAnimationFrame(() => {
          frame = 0;
          setFeed(latest.current);
        });
      }
    }, lost).then((unlisten) => {
      if (cancelled || failed) unlisten();
      else close = unlisten;
    }).catch(lost);

    return () => {
      cancelled = true;
      clearTimeout(retryTimer);
      cancelAnimationFrame(frame);
      close?.();
      invalidEvents?.removeEventListener('invalid', lost);
    };
  }, [client, invalidEvents, attempt]);

  return { feed, retry, getLiveSnapshot };
}
