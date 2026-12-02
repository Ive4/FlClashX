import { useCallback, useEffect, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { BackupAction, CloudAccountId, SnippetAccount, SnippetAuthorization, SnippetProvider } from '../api/generated';
import { Button } from '../components/ui/button';
import { IosSheet } from '../components/ui/ios-sheet';
import { errorMessage } from '../shell/errors';

export function SnippetBrowserAuthorization({ client, provider, expected, enabled, onLinked }: {
  client: AppClient; provider: SnippetProvider; expected: CloudAccountId | null; enabled: boolean;
  onLinked: (account: SnippetAccount) => void;
}) {
  const [challenge, setChallenge] = useState<SnippetAuthorization>();
  const [starting, setStarting] = useState(false);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState('');
  const active = useRef<SnippetAuthorization | undefined>(undefined);
  const generation = useRef(0);
  const requesting = useRef(false);

  const write = useCallback(async (action: BackupAction) => {
    const result = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action } });
    return result.kind === 'backup' ? result.reply : undefined;
  }, [client]);

  const cancel = useCallback(() => {
    generation.current += 1;
    const previous = active.current;
    active.current = undefined;
    if (previous) void write({
      kind: 'cancelSnippetAuthorization', provider, authorization: previous.id,
    }).catch(() => {});
  }, [provider, write]);

  useEffect(() => cancel, [cancel]);

  useEffect(() => {
    if (!challenge || !enabled) return;
    const run = generation.current;
    let waiting = true;
    const timer = setTimeout(() => {
      void write({ kind: 'pollSnippetAuthorization', provider, authorization: challenge.id }).then((reply) => {
        if (!waiting || generation.current !== run) return;
        if (reply?.kind === 'snippetAuthorization') {
          active.current = reply.challenge;
          setChallenge(reply.challenge);
        } else if (reply?.kind === 'snippetAccount' && reply.account) {
          active.current = undefined;
          setChallenge(undefined);
          setOpening(false);
          setError('');
          onLinked(reply.account);
        }
      }).catch((reason: unknown) => {
        if (!waiting || generation.current !== run) return;
        cancel();
        setChallenge(undefined);
        setOpening(false);
        setError(errorMessage(reason));
      });
    }, challenge.retryAfterMs);
    return () => {
      waiting = false;
      clearTimeout(timer);
    };
  }, [cancel, challenge, enabled, onLinked, provider, write]);

  async function begin() {
    if (!enabled || requesting.current) return;
    requesting.current = true;
    const run = ++generation.current;
    setStarting(true);
    setError('');
    try {
      const reply = await write({ kind: 'beginSnippetAuthorization', provider, expected });
      if (reply?.kind !== 'snippetAuthorization') return;
      if (generation.current !== run) {
        void write({ kind: 'cancelSnippetAuthorization', provider, authorization: reply.challenge.id }).catch(() => {});
        return;
      }
      active.current = reply.challenge;
      setChallenge(reply.challenge);
    } catch (reason) {
      if (generation.current === run) setError(errorMessage(reason));
    } finally {
      requesting.current = false;
      if (generation.current === run) setStarting(false);
    }
  }

  async function openBrowser() {
    const selected = active.current;
    if (!selected || opening) return;
    const run = generation.current;
    setOpening(true);
    setError('');
    try {
      await write({ kind: 'openSnippetAuthorization', provider, authorization: selected.id });
    } catch (reason) {
      if (generation.current === run) setError(errorMessage(reason));
    } finally {
      if (generation.current === run) setOpening(false);
    }
  }

  return <div className="ios-stack px-4 pb-4">
    <Button variant="outline" disabled={!enabled || starting} onClick={() => void begin()}>
      {starting ? '正在申请授权' : '在浏览器授权'}
    </Button>
    {!challenge && error && <p role="alert" className="text-error">{error}</p>}
    {challenge && <IosSheet title="浏览器授权" onClose={() => {
      cancel();
      setChallenge(undefined);
      setOpening(false);
      setError('');
    }}>
      <div className="ios-stack">
        {challenge.userCode && <>
          <p>验证代码 <code className="select-all">{challenge.userCode}</code></p>
          <Button variant="plain" onClick={() => {
            if (!navigator.clipboard) {
              setError('可选中验证代码手动复制。');
              return;
            }
            const run = generation.current;
            void navigator.clipboard.writeText(challenge.userCode)
              .catch(() => { if (generation.current === run) setError('可选中验证代码手动复制。'); });
          }}>复制代码</Button>
        </>}
        <Button disabled={opening} onClick={() => void openBrowser()}>打开浏览器</Button>
        <p role="status" className="ios-detail">等待浏览器授权</p>
        {error && <p role="alert" className="text-error">{error}</p>}
      </div>
    </IosSheet>}
  </div>;
}
