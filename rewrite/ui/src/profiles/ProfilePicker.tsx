import { Check, Plus } from 'lucide-react';
import { useRef, useState } from 'react';
import { Link } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ActiveConfig, ProfileId, ProfileList, ReadRequest } from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';
import { errorMessage } from '../shell/errors';
import { currentProfileId, skippedProfileIssues } from './profile-activation';

export const profileListRequest = { kind: 'profiles', query: { kind: 'list' } } satisfies ReadRequest;

export function ProfilePicker({
  client, list, config, enabled, onClose, onSaved,
}: {
  client: AppClient;
  list: ProfileList | null;
  config: ActiveConfig | undefined;
  enabled: boolean;
  onClose: () => void;
  onSaved?: () => void;
}) {
  const [saved, setSaved] = useState<{ before: ProfileList; list: ProfileList }>();
  const [pending, setPending] = useState(false);
  const [feedback, setFeedback] = useState<{ message: string; error?: boolean }>();
  const busy = useRef(false);
  const current = saved && (!list || saved.before === list) ? saved.list : list;
  const activeId = currentProfileId(config);
  const revision = config?.savedRevision;
  const expected = config?.runningRevision ?? revision;
  const appliedRevision = config?.runningRevision ?? config?.latestApply?.savedRevision;

  async function saveEnabled(ids: ProfileId[]) {
    if (!current || !enabled || busy.current) return;
    busy.current = true;
    setPending(true);
    setFeedback(undefined);
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: { kind: 'setEnabled', ids } },
      });
      if (result.kind === 'profiles' && result.reply.kind === 'setEnabled') {
        setSaved({ before: list ?? current, list: result.reply.list });
        setFeedback({ message: '订阅顺序已保存' });
        onSaved?.();
      }
    } catch (reason) {
      setFeedback({ message: errorMessage(reason), error: true });
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  async function apply() {
    if (!enabled || !revision || !expected || busy.current) return;
    busy.current = true;
    setPending(true);
    setFeedback(undefined);
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: { kind: 'apply', revision, expected } },
      });
      if (result.kind === 'profiles' && result.reply.kind === 'apply') {
        const { receipt } = result.reply;
        if (receipt.issues.length && receipt.savedRevision !== receipt.runningRevision) {
          setFeedback({ message: errorMessage(receipt.issues[0]), error: true });
        } else if (receipt.issues.length) {
          setFeedback({ message: skippedProfileIssues(receipt).size ? '部分订阅未生效' : '配置已应用，有警告' });
          onSaved?.();
        } else {
          setFeedback({ message: receipt.runningRevision === revision ? '配置已应用' : '配置将在下次连接时使用' });
          onSaved?.();
        }
      }
    } catch (reason) {
      setFeedback({ message: errorMessage(reason), error: true });
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <IosSheet title="切换订阅" onClose={onClose}>
      <IosGroupedSection>
        {current?.profiles.length ? current.profiles.map((profile) => (
          <div className="ios-tile" key={profile.id}>
            <button
              aria-pressed={current.enabledIds[0] === profile.id}
              className="ios-interactive flex min-h-11 min-w-0 flex-1 items-center gap-2 text-start"
              disabled={!enabled || pending}
              type="button"
              onClick={() => {
                if (current.enabledIds[0] !== profile.id) {
                  void saveEnabled([profile.id, ...current.enabledIds.filter((id) => id !== profile.id)]);
                }
              }}
            >
              <span className="ios-tile-label font-medium">{profile.label}</span>
              {activeId === profile.id && <span className="ios-badge">当前使用</span>}
              {current.enabledIds[0] === profile.id && <Check className="size-5 shrink-0 text-accent" aria-hidden="true" />}
            </button>
            <Switch
              aria-label={`启用${profile.label}`}
              checked={current.enabledIds.includes(profile.id)}
              disabled={!enabled || pending}
              onCheckedChange={(checked) => void saveEnabled(checked
                ? [...current.enabledIds, profile.id]
                : current.enabledIds.filter((id) => id !== profile.id))}
            />
          </div>
        )) : <p className="ios-tile text-muted">{current ? '暂无订阅' : '暂未读取到订阅'}</p>}
      </IosGroupedSection>
      {feedback && (
        <p className={feedback.error ? 'mt-3 text-error' : 'mt-3 text-muted'} role={feedback.error ? 'alert' : 'status'}>
          {feedback.message}
        </p>
      )}
      <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
        <Button asChild variant="plain"><Link to="/profiles/import" onClick={onClose}>
          <Plus className="size-4" aria-hidden="true" />添加订阅
        </Link></Button>
        {revision && revision !== appliedRevision && !!current?.enabledIds.length && (
          <Button disabled={!enabled || pending} onClick={() => void apply()}>应用配置</Button>
        )}
      </div>
    </IosSheet>
  );
}
