import { useId, useRef, useState, type FormEvent } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileSubscriptionSchedule } from '../api/generated';
import { isAppError, isDurationSeconds } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';
import { errorMessage } from '../shell/errors';

const invalidInterval = '请输入大于 0 的整数分钟。';

function secondsFromMinutes(minutes: string) {
  if (!/^\d+$/.test(minutes)) return undefined;
  const seconds = BigInt(minutes) * 60n;
  if (seconds < 1n || seconds > 9_223_372_036_854_775_807n) return undefined;
  const value = seconds.toString();
  return isDurationSeconds(value) ? value : undefined;
}

export function SubscriptionScheduleSheet({ client, enabled, label, schedule, onClose, onReload, onSaved }: {
  client: AppClient;
  enabled: boolean;
  label: string;
  schedule: ProfileSubscriptionSchedule;
  onClose: () => void;
  onReload: () => void;
  onSaved: () => void;
}) {
  const initialMinutes = (BigInt(schedule.intervalSeconds) / 60n || 1n).toString();
  const [autoUpdate, setAutoUpdate] = useState(schedule.autoUpdate);
  const [minutes, setMinutes] = useState(initialMinutes);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const busy = useRef(false);
  const help = useId();

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!enabled || busy.current) return;
    const intervalSeconds = minutes.trim() === initialMinutes ? undefined : secondsFromMinutes(minutes.trim());
    if (autoUpdate && minutes.trim() !== initialMinutes && !intervalSeconds) {
      setError(invalidInterval);
      return;
    }
    busy.current = true;
    setPending(true);
    setError(undefined);
    try {
      const reply = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: {
          kind: 'saveSubscriptionSchedule', expected: schedule, autoUpdate, ...(intervalSeconds && { intervalSeconds }),
        } },
      });
      if (reply.kind === 'profiles' && reply.reply.kind === 'saveSubscriptionSchedule') onSaved();
    } catch (reason) {
      if (isAppError(reason) && reason.field === 'subscriptionSchedule') {
        onReload();
        setError('自动更新设置已变化，请关闭后重新打开。');
      } else {
        setError(isAppError(reason) && reason.field === 'intervalSeconds' ? invalidInterval : errorMessage(reason));
      }
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <IosSheet title="自动更新设置" onClose={() => { if (!busy.current) onClose(); }}>
      <form className="space-y-3" onSubmit={submit}>
        <p className="ios-detail wrap-anywhere">{label}</p>
        <label className="ios-tile ios-card flex items-center justify-between gap-3">
          <span>自动更新</span>
          <Switch aria-label="自动更新" checked={autoUpdate} disabled={!enabled || pending}
            onCheckedChange={(checked) => { setAutoUpdate(checked); setError(undefined); }} />
        </label>
        {autoUpdate && <label className="block space-y-2">
          <span className="ios-detail">更新间隔（分钟）</span>
          <input className="ios-field" value={minutes} inputMode="numeric" maxLength={18} aria-describedby={help}
            disabled={!enabled || pending} onChange={(event) => { setMinutes(event.target.value); setError(undefined); }} />
        </label>}
        <p className="ios-detail" id={help}>
          {autoUpdate ? '应用每 20 分钟检查一次，到达更新间隔后自动下载。' : '关闭后仍可手动更新此订阅。'}
        </p>
        {error && <p className="text-error" role="alert">{error}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" variant="outline" disabled={pending} onClick={onClose}>取消</Button>
          <Button type="submit" disabled={!enabled || pending}>{pending ? '正在保存' : '保存'}</Button>
        </div>
      </form>
    </IosSheet>
  );
}
