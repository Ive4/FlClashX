import { useMemo, useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { ProfileId, ReadRequest, ResourceKind, SessionId } from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection, IosGroupLink, IosGroupTile } from '../components/ui/ios-grouped';
import { profileListRequest } from '../profiles/profile-activation';
import { ProfileEditSheet } from '../profiles/ProfilesPage';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';

const resourceLabels = {
  ruleProvider: '规则集', proxyProvider: '代理集', geodata: '地理数据', script: '脚本',
} satisfies Record<ResourceKind, string>;
const nativeWindow: Window & { __FLCLASH_VIEWER__?: string } = window;

export function ProfileResourcesPage({ client, session, enabled, subscriber }: {
  client: AppClient; session: SessionId | null; enabled: boolean; subscriber: number;
}) {
  const [params, setParams] = useSearchParams();
  const [refresh, setRefresh] = useState(0);
  const [editing, setEditing] = useState<{ id: ProfileId; focus: 'ruleProvider' | 'script' }>();
  const read = useAppRead(client, profileListRequest, session, { enabled, refresh });
  const list = read.kind === 'success' && read.reply.kind === 'profiles' && read.reply.reply.kind === 'list'
    ? read.reply.reply.list : null;
  const requested = params.get('profile');
  const profile = list?.profiles.find(({ id }) => id === requested)
    ?? list?.profiles.find(({ id }) => list.enabledIds.includes(id)) ?? list?.profiles[0];
  const id = profile?.id;
  const request = useMemo(() => id ? ({
    kind: 'profiles', query: { kind: 'resources', id },
  } satisfies ReadRequest) : profileListRequest, [id]);
  const scope = session && id ? `${session}:${id}` : null;
  const resourcesRead = useAppRead(client, request, scope, { enabled, refresh });
  const resources = resourcesRead.kind === 'success' && resourcesRead.reply.kind === 'profiles'
    && resourcesRead.reply.reply.kind === 'resources' ? resourcesRead.reply.reply.resources : null;
  const ruleFiles = resources?.files.filter(({ kind }) => kind === 'ruleProvider') ?? [];
  const otherFiles = resources?.files.filter(({ kind }) => kind !== 'ruleProvider') ?? [];
  const scriptAvailable = profile?.format === 'yaml' && resources?.files.length === 0;
  const failure = read.kind === 'error' ? read.error : resourcesRead.kind === 'error' ? resourcesRead.error : undefined;

  function refreshResources() {
    setRefresh((value) => value + 1);
  }

  function closeEditor() {
    setEditing(undefined);
    refreshResources();
  }

  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>资源</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="配置资源">
          {profile && list ? (
            <label className="grid gap-1 p-4">
              <span>所属配置</span>
              <select className="ios-field" value={profile.id} disabled={!enabled}
                onChange={(event) => setParams({ profile: event.target.value }, { replace: true })}>
                {list.profiles.map(({ id: profileId, label }) => <option key={profileId} value={profileId}>{label}</option>)}
              </select>
            </label>
          ) : read.kind !== 'error' && (
            <IosGroupTile label={list ? '暂无配置' : enabled ? '正在读取配置' : '宿主暂不可用'} />
          )}
          <IosGroupLink to={id && ruleFiles.length ? `/profiles?from=resources&profile=${encodeURIComponent(id)}` : '/profiles'}
            label={ruleFiles.length ? '前往配置应用' : '前往配置'} />
        </IosGroupedSection>
        {profile && resources && <>
          <IosGroupedSection title="规则集">
            {ruleFiles.length ? ruleFiles.map(({ provider }) => (
              <IosGroupTile key={`${provider.sourceId}:${provider.name}`} label={provider.name} detail="本地规则文件" />
            )) : <IosGroupTile label="尚无已授权的本地规则文件" />}
            {profile.format === 'yaml' && nativeWindow.__FLCLASH_VIEWER__ && (
              <Button className="m-2" variant="outline" disabled={!enabled}
                aria-haspopup="dialog" onClick={() => setEditing({ id: profile.id, focus: 'ruleProvider' })}>
                管理本地规则文件
              </Button>
            )}
          </IosGroupedSection>
          <IosGroupedSection title="脚本">
            <IosGroupTile label={resources.savedScriptRevision ? '已保存 JavaScript' : '尚未保存 JavaScript'} />
            {scriptAvailable && <Button className="m-2" variant="outline" disabled={!enabled}
              aria-haspopup="dialog" onClick={() => setEditing({ id: profile.id, focus: 'script' })}>管理订阅脚本</Button>}
          </IosGroupedSection>
          {!!otherFiles.length && <IosGroupedSection title="其他配置资源">
            {otherFiles.map(({ kind, provider }) => (
              <IosGroupTile key={`${kind}:${provider.sourceId}:${provider.name}`} label={provider.name} detail={resourceLabels[kind]} />
            ))}
          </IosGroupedSection>}
        </>}
        {profile && resourcesRead.kind === 'loading' && <p className="ios-detail" role="status">正在读取配置资源</p>}
        {failure !== undefined && <p className="text-error" role="alert">{errorMessage(failure)}</p>}
        {enabled && <Button variant="outline" onClick={refreshResources}>重新读取</Button>}
      </div>
      {profile && session && editing?.id === profile.id && (
        <ProfileEditSheet profile={profile} client={client} session={session} enabled={enabled} subscriber={subscriber}
          initialFocus={editing.focus} onSaved={closeEditor} onClose={closeEditor} />
      )}
    </>
  );
}
