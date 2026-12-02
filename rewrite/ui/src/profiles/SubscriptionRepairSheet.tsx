import { useRef, useState, type FormEvent } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileSummary, SubscriptionIdentityEdit } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { IosSheet } from '../components/ui/ios-sheet';
import { profileSourceError } from '../shell/errors';

type IdentityMode = 'keep' | SubscriptionIdentityEdit['kind'];

function repairError(reason: unknown, mode: IdentityMode) {
  if (isAppError(reason)) {
    if (reason.field === 'url') {
      return reason.code === 'version_conflict' ? '这个链接已用于其他订阅。' : '请输入有效的订阅链接。';
    }
    if (reason.field === 'remoteConnection' && reason.code === 'version_conflict') {
      return '订阅已变化，请关闭后重新打开。';
    }
    if (reason.field === 'ageIdentity' || (reason.field === 'ageCredential' && mode === 'paste')) {
      return '请检查新私钥是否有效且与此订阅匹配。';
    }
    if (reason.field === 'subscriptionPlaintext') return '此链接返回明文配置。保留原私钥后可更新链接。';
  }
  return profileSourceError(reason);
}

export function SubscriptionRepairSheet({ client, profile, enabled, onClose, onSaved }: {
  client: AppClient;
  profile: ProfileSummary;
  enabled: boolean;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [mode, setMode] = useState<IdentityMode>('keep');
  const [hasUrl, setHasUrl] = useState(false);
  const [hasKey, setHasKey] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const busy = useRef(false);
  const canSubmit = enabled && !pending && (hasUrl || mode !== 'keep') && (mode !== 'paste' || hasKey);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSubmit || busy.current) return;
    const values = new FormData(event.currentTarget);
    const url = String(values.get('url') ?? '').trim();
    const identity: SubscriptionIdentityEdit | undefined = mode === 'keep' ? undefined : mode === 'file' ? { kind: 'file' }
      : { kind: 'paste', value: String(values.get('age') ?? '').trim() };
    busy.current = true;
    setPending(true);
    setError(undefined);
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: {
          kind: 'repairSubscription', id: profile.id, expected: profile.draftRevision,
          ...(url && { url }), ...(identity && { identity }),
        } },
      });
      if (result.kind === 'profiles' && result.reply.kind === 'repairSubscription') onSaved();
    } catch (reason) {
      setError(repairError(reason, mode));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  function close() {
    if (!busy.current) onClose();
  }

  return (
    <IosSheet title="更新订阅链接或私钥" onClose={close}>
      <form className="space-y-3" onSubmit={(event) => void submit(event)}>
        <p className="ios-detail wrap-anywhere">{profile.label}</p>
        <label className="block space-y-2">
          <span className="ios-detail">新订阅链接</span>
          <input className="ios-field" name="url" type="url" maxLength={16384} autoComplete="off" spellCheck={false}
            placeholder="留空时使用当前链接" disabled={!enabled || pending}
            onChange={(event) => { setHasUrl(Boolean(event.target.value.trim())); setError(undefined); }} />
        </label>
        <label className="block space-y-2">
          <span className="ios-detail">age 私钥</span>
          <select className="ios-field" value={mode} disabled={!enabled || pending}
            onChange={(event) => {
              const value = event.target.value;
              if (value === 'keep' || value === 'paste' || value === 'file') setMode(value);
              setHasKey(false);
              setError(undefined);
            }}>
            <option value="keep">保留已保存的私钥</option>
            <option value="paste">粘贴新私钥</option>
            <option value="file">选择新的身份文件</option>
          </select>
        </label>
        {mode === 'paste' && <label className="block space-y-2">
          <span className="ios-detail">新 age 私钥</span>
          <input className="ios-field" name="age" type="password" autoComplete="off" maxLength={65536} spellCheck={false}
            disabled={!enabled || pending} onChange={(event) => { setHasKey(Boolean(event.target.value.trim())); setError(undefined); }} />
        </label>}
        <p className="ios-detail">验证新订阅成功后才会保存。验证失败时会保留当前配置。</p>
        {error && <p className="text-error" role="alert">{error}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" variant="outline" disabled={pending} onClick={close}>取消</Button>
          <Button type="submit" disabled={!canSubmit}>{pending ? '正在验证' : '验证并保存'}</Button>
        </div>
      </form>
    </IosSheet>
  );
}
