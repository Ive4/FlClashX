import { useEffect, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileSummary } from '../api/generated';
import { IosSheet } from '../components/ui/ios-sheet';
import { errorMessage } from '../shell/errors';

type QrResult = { kind: 'ready'; png: string } | { kind: 'error'; message: string };

export function SubscriptionQrSheet({ client, profile, enabled, onClose }: {
  client: AppClient;
  profile: ProfileSummary;
  enabled: boolean;
  onClose: () => void;
}) {
  const [result, setResult] = useState<QrResult>();
  const { id } = profile;

  useEffect(() => {
    if (!enabled) return;
    let current = true;
    setResult(undefined);
    void client.write({
      requestId: newRequestId(), action: { kind: 'native', action: { kind: 'showSubscriptionQr', id } },
    }).then((reply) => {
      if (current && reply.kind === 'native' && reply.reply.kind === 'subscriptionQr') {
        setResult({ kind: 'ready', png: reply.reply.png });
      }
    }).catch((reason: unknown) => {
      if (current) setResult({ kind: 'error', message: errorMessage(reason) });
    });
    return () => { current = false; };
  }, [client, id, enabled]);

  return (
    <IosSheet title="订阅二维码" onClose={onClose}>
      {!enabled ? <p className="text-muted" role="status">宿主暂不可用</p>
        : result?.kind === 'ready' ? (
          <div className="space-y-3">
            <img className="mx-auto aspect-square w-full max-w-80 [image-rendering:pixelated]"
              src={`data:image/png;base64,${result.png}`} alt="订阅链接二维码" />
            <p className="ios-detail wrap-anywhere">扫码可导入「{profile.label}」。二维码含订阅链接，请妥善保管。</p>
          </div>
        ) : result?.kind === 'error' ? <p className="text-error" role="alert">{result.message}</p>
          : <p className="text-muted" role="status">正在生成二维码</p>}
    </IosSheet>
  );
}
