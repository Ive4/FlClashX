import { useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileSummary } from '../api/generated';
import { Button } from '../components/ui/button';
import { IosSheet } from '../components/ui/ios-sheet';
import { errorMessage } from '../shell/errors';

export function ProfileExportSheet({ client, profile, enabled, onClose, onSaved }: {
  client: AppClient;
  profile: ProfileSummary;
  enabled: boolean;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const busy = useRef(false);

  function close() {
    if (!busy.current) onClose();
  }

  async function exportProfile() {
    if (!enabled || busy.current) return;
    busy.current = true;
    setPending(true);
    setError(undefined);
    try {
      const reply = await client.write({
        requestId: newRequestId(), action: { kind: 'native', action: {
          kind: 'exportProfile', id: profile.id, expected: profile.draftRevision,
        } },
      });
      if (reply.kind === 'native' && reply.reply.kind === 'profileExported' && reply.reply.saved) onSaved();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <IosSheet title="导出配置" onClose={close}>
      <p className="text-muted wrap-anywhere">将「{profile.label}」保存到文件。配置可能包含节点账号和密码，请妥善保管。</p>
      {error && <p className="mt-3 text-error" role="alert">{error}</p>}
      <div className="mt-3 flex flex-wrap justify-end gap-2">
        <Button type="button" variant="plain" disabled={pending} onClick={close}>取消</Button>
        <Button type="button" onClick={() => void exportProfile()} disabled={!enabled || pending}>
          {pending ? '正在导出' : '选择保存位置'}
        </Button>
      </div>
    </IosSheet>
  );
}
