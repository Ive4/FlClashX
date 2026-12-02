import { ArrowDown, ArrowUp } from 'lucide-react';
import { useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileAction, ProfileList, ProfileSummary } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { IosGroupedSection } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { errorMessage } from '../shell/errors';

export type ProfileListEdit = { kind: 'sort'; profiles: ProfileSummary[] } | { kind: 'delete'; profile: ProfileSummary };

export function ProfileListSheet({ edit, client, enabled, active, applied, onClose, onReload, onSaved }: {
  edit: ProfileListEdit;
  client: AppClient;
  enabled: boolean;
  active: boolean;
  applied: boolean;
  onClose: () => void;
  onReload: () => void;
  onSaved: (list: ProfileList) => void;
}) {
  const [draft, setDraft] = useState(() => edit.kind === 'sort' ? edit.profiles : []);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<{ message: string; stale: boolean }>();
  const busy = useRef(false);
  const sorting = edit.kind === 'sort';
  const changed = sorting && draft.some((profile, index) => profile.id !== edit.profiles[index]?.id);

  function move(index: number, offset: number) {
    const from = draft[index];
    const to = draft[index + offset];
    if (!from || !to) return;
    const next = [...draft];
    next[index] = to;
    next[index + offset] = from;
    setDraft(next);
    setFailure(undefined);
  }

  function close() {
    if (!busy.current) onClose();
  }

  async function submit() {
    if (!enabled || busy.current || failure?.stale || (sorting && !changed)) return;
    busy.current = true;
    setPending(true);
    setFailure(undefined);
    const action: ProfileAction = sorting
      ? { kind: 'reorder', expected: edit.profiles.map(({ id }) => id), ids: draft.map(({ id }) => id) }
      : { kind: 'delete', id: edit.profile.id, expected: edit.profile.draftRevision };
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action },
      });
      if (result.kind === 'profiles' && (result.reply.kind === 'reorder' || result.reply.kind === 'delete')) {
        onSaved(result.reply.list);
      }
    } catch (reason) {
      setFailure({ message: errorMessage(reason), stale: isAppError(reason) && reason.code === 'version_conflict' });
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <IosSheet title={sorting ? '订阅排序' : '删除订阅'} onClose={close}>
      {sorting ? (
        <IosGroupedSection>
          {draft.map((profile, index) => (
            <div className="ios-tile" key={profile.id}>
              <span className="ios-tile-label wrap-anywhere">{profile.label}</span>
              <Button type="button" variant="icon" aria-label={`上移 ${profile.label}`}
                disabled={!enabled || pending || failure?.stale || index === 0} onClick={() => move(index, -1)}>
                <ArrowUp className="size-4" aria-hidden="true" />
              </Button>
              <Button type="button" variant="icon" aria-label={`下移 ${profile.label}`}
                disabled={!enabled || pending || failure?.stale || index === draft.length - 1} onClick={() => move(index, 1)}>
                <ArrowDown className="size-4" aria-hidden="true" />
              </Button>
            </div>
          ))}
        </IosGroupedSection>
      ) : (
        <div className="space-y-2 text-muted wrap-anywhere">
          <p>删除「{edit.profile.label}」及其本地配置。</p>
          {active && <p>当前连接会继续使用已加载的配置。</p>}
          {(active || applied) && <p>若要继续使用其他订阅，请重新应用配置。</p>}
        </div>
      )}
      {failure && <p className="mt-3 text-error" role="alert">{failure.message}</p>}
      <div className="mt-3 flex flex-wrap justify-end gap-2">
        <Button type="button" variant="plain" disabled={pending} onClick={close}>取消</Button>
        {failure?.stale ? (
          <Button type="button" disabled={!enabled} onClick={onReload}>重新读取</Button>
        ) : (
          <Button type="button" variant={sorting ? 'primary' : 'outline'} className={sorting ? undefined : 'text-error'}
            disabled={!enabled || pending || (sorting && !changed)} onClick={() => void submit()}>
            {sorting ? (pending ? '正在保存' : '保存') : (pending ? '正在删除' : '确认删除')}
          </Button>
        )}
      </div>
    </IosSheet>
  );
}
