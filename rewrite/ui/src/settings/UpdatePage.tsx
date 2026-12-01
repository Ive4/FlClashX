import { useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { UpdateAction, UpdateReply } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';

export function UpdatePage({ client, enabled }: { client: AppClient; enabled: boolean }) {
  const [result, setResult] = useState<UpdateReply>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const busy = useRef(false);

  async function submit(action: UpdateAction) {
    if (!enabled || busy.current) return;
    busy.current = true;
    setPending(true);
    setError(undefined);
    try {
      const response = await client.write({ requestId: newRequestId(), action: { kind: 'update', action } });
      if (response.kind === 'update') setResult(response.reply);
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>应用更新</PageTitle>
      <Card className="space-y-3 p-4">
        {result?.kind === 'current' && <p role="status">已是最新版本</p>}
        {result?.kind === 'available' && <p role="status">可更新至 {result.version}</p>}
        {result?.kind === 'installed' && <p role="status">已安装 {result.verifiedVersion}</p>}
        {error && <p role="alert" className="text-error">{error}</p>}
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" disabled={!enabled || pending} onClick={() => void submit({ kind: 'check', channel: 'stable' })}>
            {pending ? '正在处理' : '检查更新'}
          </Button>
          {result?.kind === 'available' && <Button
            disabled={!enabled || pending}
            onClick={() => void submit({ kind: 'install', offerId: result.offerId })}
          >安装更新</Button>}
        </div>
      </Card>
    </>
  );
}
