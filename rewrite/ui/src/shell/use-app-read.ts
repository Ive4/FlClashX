import { useEffect, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type { ReadReply, ReadRequest } from '../api/generated';

type Result = { kind: 'idle' | 'loading' } | { kind: 'error'; error: unknown } | { kind: 'success'; reply: ReadReply };

export function useAppRead(
  client: AppClient,
  request: ReadRequest,
  scope: string | null,
  { enabled, interval, refresh }: { enabled: boolean; interval?: number; refresh?: number },
): Result {
  const [response, setResponse] = useState<{ scope: string; result: Result }>();

  useEffect(() => {
    if (scope === null || !enabled) return;
    const readScope = scope;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function read() {
      try {
        const reply = await client.read(request);
        if (!cancelled) setResponse({ scope: readScope, result: { kind: 'success', reply } });
      } catch (error) {
        if (!cancelled) setResponse({ scope: readScope, result: { kind: 'error', error } });
      } finally {
        if (!cancelled && interval) timer = setTimeout(read, interval);
      }
    }

    void read();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [client, request, scope, enabled, interval, refresh]);

  if (scope === null) return { kind: 'idle' };
  if (response?.scope !== scope) return { kind: enabled ? 'loading' : 'idle' };
  return response.result;
}
