import { ChevronRight, Plus } from 'lucide-react';
import { useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  ActiveConfig, ApplicationRef, ApplicationRoute, ApplicationRule, Capabilities, GroupCandidate, GroupRef, ProfileRevision,
  ReadRequest, SessionId,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupLink, IosGroupedSection, IosGroupTile } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { profileListRequest } from '../profiles/profile-activation';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
import { applicationRuleCountLabel, useSettingsView } from './SettingsControls';

type View = { client: AppClient; session: SessionId | null; enabled: boolean };
const groupsRequest = { kind: 'settings', query: { kind: 'applicationGroups' } } satisfies ReadRequest;
const recentRequest = {
  kind: 'records',
  query: { kind: 'page', query: { feed: 'recent', limit: 100, sort: 'newest', filters: {}, cursor: null } },
} satisfies ReadRequest;

const actions = {
  profile: '配置规则',
  direct: '直连',
  reject: '拒绝',
  group: '指定策略组',
};

function identity(application: ApplicationRef) {
  switch (application.kind) {
    case 'desktopProgram': return application.applicationId;
    case 'androidPackage': return application.packageName;
    case 'managedIosApp': return application.bundleId;
  }
}

function applicationName(value: string) {
  return value.split(/[/\\]/).at(-1) || value;
}

function applicationKey(value: string) {
  return /\bWindows\b/.test(navigator.userAgent) ? value.toLowerCase().replaceAll('/', '\\') : value;
}

function settingLabel(value?: boolean | null) {
  return typeof value === 'boolean' ? value ? '开启' : '关闭' : '—';
}

function groupKey({ sourceId, name }: GroupRef) {
  return JSON.stringify([sourceId, name]);
}

export function ApplicationProxySettings({ client, session, enabled, capabilities }: View & {
  capabilities: Capabilities | undefined;
}) {
  const { settings } = useSettingsView(client, session, enabled);
  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>应用代理</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="应用接管">
          <IosGroupTile label="接管范围" detail={capabilities?.desktopAppRoutes
            ? '连接到本地代理的请求'
            : '当前宿主暂未提供按应用接管的操作'} />
          {capabilities?.desktopAppRoutes && <IosGroupTile label="桌面匹配"
            detail="按进程名称或可执行文件路径匹配。路径规则优先。" />}
          {capabilities?.androidPackageLists && <IosGroupTile label="Android 应用名单"
            detail="按包名确定 VPN 接管范围。此宿主尚未提供名单编辑。" />}
          {capabilities?.managedPerAppVpn && <IosGroupTile label="受管应用 VPN"
            detail="接管范围由设备的受管配置决定。" />}
        </IosGroupedSection>
        <IosGroupedSection title="应用分流">
          <IosGroupLink to="/settings/rules" label="应用与分流" detail={applicationRuleCountLabel(settings?.applicationRules.rules.length)} />
        </IosGroupedSection>
      </div>
    </>
  );
}

type Draft = { kind: 'add' } | { kind: 'change'; rule: ApplicationRule };
type Edit = Draft & { revision: ProfileRevision };
type GroupChoices = { id: string; label: string; groups: GroupRef[] };

function RuleEditor({
  client, edit, choices, known, catalog, pending, loading, error, onSave, onRemove, onClose,
}: {
  client: AppClient;
  edit: Edit;
  choices: GroupChoices[];
  known: Set<string>;
  catalog: string[];
  pending: boolean;
  loading: boolean;
  error: string | undefined;
  onSave: (rule: ApplicationRule) => void;
  onRemove: () => void;
  onClose: () => void;
}) {
  const current = edit.kind === 'change' ? edit.rule : null;
  const [name, setName] = useState(current ? identity(current.application) : '');
  const [action, setAction] = useState<ApplicationRoute['kind']>(current?.route.kind ?? 'profile');
  const [chosen, setChosen] = useState<GroupCandidate[]>(() => {
    if (current?.route.kind !== 'group') return [];
    return current.route.target.kind === 'manual' ? [current.route.target.candidate] : current.route.target.candidates;
  });
  const [auto, setAuto] = useState(current?.route.kind === 'group' && current.route.target.kind === 'automatic');
  const [remove, setRemove] = useState(false);
  const [localError, setLocalError] = useState('');
  const [selecting, setSelecting] = useState(false);
  const first = chosen[0];
  const groups = choices.flatMap((choice) => choice.groups);
  const names = new Map<string, number>();
  for (const group of groups) names.set(group.name, (names.get(group.name) ?? 0) + 1);
  const visible = catalog.filter((item) => item.toLocaleLowerCase().includes(name.toLocaleLowerCase())).slice(0, 8);

  async function selectApplication() {
    setSelecting(true);
    setLocalError('');
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'native', action: { kind: 'selectApplication' } },
      });
      if (result.kind === 'native' && result.reply.kind === 'application' && result.reply.applicationId) {
        setName(result.reply.applicationId);
      }
    } catch (reason) {
      setLocalError(errorMessage(reason));
    } finally {
      setSelecting(false);
    }
  }

  function choose(group: GroupRef, checked = true) {
    const candidate = { group, nodeNameFilter: null };
    if (auto) {
      const otherSources = chosen.filter(({ group: old }) => old.sourceId !== group.sourceId);
      setChosen(checked ? [...otherSources, candidate] : otherSources);
    } else {
      setChosen([candidate]);
    }
  }

  function save() {
    setLocalError('');
    const value = name.trim();
    if (!value || (edit.kind === 'add' && known.has(applicationKey(value)))) {
      setLocalError(value ? '此应用已有规则' : '请输入进程名称或完整路径');
      return;
    }
    let route: ApplicationRoute;
    switch (action) {
      case 'profile': route = { kind: 'profile' }; break;
      case 'direct': route = { kind: 'direct' }; break;
      case 'reject': route = { kind: 'reject' }; break;
      case 'group':
        if (!first) {
          setLocalError('请选择策略组');
          return;
        }
        route = {
          kind: 'group',
          fallback: 'reject',
          target: auto ? { kind: 'automatic', candidates: [first, ...chosen.slice(1)] } : { kind: 'manual', candidate: first },
        };
        break;
    }
    onSave({ application: current?.application ?? { kind: 'desktopProgram', applicationId: value }, route });
  }

  return (
    <IosSheet title={remove ? '移除规则' : current ? applicationName(name) : '添加应用'} onClose={onClose}>
      {remove ? (
        <div className="ios-stack">
          <p className="text-muted">移除后，此应用恢复跟随默认规则。</p>
          {error && <p role="alert" className="text-error">{error}</p>}
          <div className="flex flex-wrap justify-between gap-2">
            <Button variant="plain" disabled={pending} onClick={() => setRemove(false)}>取消</Button>
            <Button variant="outline" disabled={pending} onClick={onRemove}>确认移除</Button>
          </div>
        </div>
      ) : (
        <fieldset className="ios-stack min-w-0" disabled={pending || selecting}>
          {!current && <Button variant="outline" onClick={() => void selectApplication()}>
            {selecting ? '正在选择应用' : '选择应用程序'}
          </Button>}
          {!current && <label className="grid gap-1">
            <span className="ios-detail">进程名称或完整路径</span>
            <input className="ios-field w-full" type="search" value={name} maxLength={1024}
              placeholder="搜索最近应用或手动输入" onChange={(event) => setName(event.target.value)} />
          </label>}
          {!current && visible.length > 0 && <IosGroupedSection title="最近使用">
            {visible.map((item) => <button type="button" className="ios-tile ios-interactive w-full" key={item}
              onClick={() => setName(item)}>
              <span className="ios-tile-label text-left">
                <strong className="block">{applicationName(item)}</strong>
                <span className="ios-detail block">{item}</span>
              </span>
            </button>)}
          </IosGroupedSection>}
          <label className="grid gap-1">
            <span className="ios-detail">分流方式</span>
            <select className="ios-field w-full" value={action} onChange={(event) => {
              const value = event.target.value;
              if (value === 'profile' || value === 'direct' || value === 'reject' || value === 'group') setAction(value);
            }}>
              <option value="profile">{actions.profile}</option>
              <option value="direct">{actions.direct}</option>
              <option value="reject">{actions.reject}</option>
              <option value="group">{actions.group}</option>
            </select>
          </label>
          {action === 'group' && (
            <div className="ios-stack">
              <label className="grid gap-1">
                <span className="ios-detail">选择方式</span>
                <select className="ios-field w-full" value={auto ? 'auto' : 'manual'} onChange={(event) => {
                  const automatic = event.target.value === 'auto';
                  setAuto(automatic);
                  if (!automatic) setChosen(chosen.slice(0, 1));
                }}>
                  <option value="manual">手动指定</option>
                  <option value="auto">自动选择</option>
                </select>
              </label>
              {!groups.length && !first && <p className="ios-detail">{loading ? '正在读取策略组' : '请先启用包含策略组的配置。'}</p>}
              {!auto && (
                <label className="grid gap-1">
                  <span className="ios-detail">策略组</span>
                  <select className="ios-field w-full" value={first ? groupKey(first.group) : ''}
                    onChange={(event) => {
                      const group = groups.find((option) => groupKey(option) === event.target.value);
                      if (group) choose(group);
                    }}>
                    <option value="" disabled>选择策略组</option>
                    {first && !groups.some((group) => groupKey(group) === groupKey(first.group)) &&
                      <option value={groupKey(first.group)}>{first.group.name} · 当前不可用</option>}
                    {choices.map(({ id, label, groups }) => (
                      <optgroup key={id} label={label}>
                        {groups.map((group) => <option key={groupKey(group)} value={groupKey(group)}>
                          {names.get(group.name) === 1 ? group.name : `${group.name} · ${label}`}
                        </option>)}
                      </optgroup>
                    ))}
                  </select>
                </label>
              )}
              {auto && choices.map(({ id, label, groups }) => <IosGroupedSection key={id} title={label}>
                {groups.map((group) => (
                  <label key={groupKey(group)} className="ios-tile">
                    <span className="ios-tile-label">{group.name}</span>
                    <input type="checkbox" checked={chosen.some((candidate) => groupKey(candidate.group) === groupKey(group))}
                      onChange={(event) => choose(group, event.target.checked)} />
                  </label>
                ))}
              </IosGroupedSection>)}
              {chosen.map((candidate, index) => <label key={groupKey(candidate.group)} className="grid gap-1">
                <span className="ios-detail">{candidate.group.name} · 节点名称包含（可选）</span>
                <input className="ios-field w-full" value={candidate.nodeNameFilter ?? ''}
                  onChange={(event) => setChosen(chosen.map((item, at) => at === index
                    ? { ...item, nodeNameFilter: event.target.value || null } : item))} />
              </label>)}
            </div>
          )}
          {(localError || error) && <p role="alert" className="text-error">{localError || error}</p>}
          <div className="flex flex-wrap justify-between gap-2">
            {current && <Button variant="plain" className="text-error" disabled={pending} onClick={() => setRemove(true)}>移除规则</Button>}
            <div className="ml-auto flex gap-2">
              <Button variant="plain" disabled={pending} onClick={onClose}>取消</Button>
              <Button disabled={pending} onClick={save}>保存</Button>
            </div>
          </div>
        </fieldset>
      )}
    </IosSheet>
  );
}

export function ApplicationRulesPage({
  client, session, enabled, capabilities, config,
}: View & { capabilities: Capabilities | undefined; config: ActiveConfig | undefined }) {
  const [params] = useSearchParams();
  const [edit, setEdit] = useState<Edit | null>(null);
  const [error, setError] = useState<string>();
  const [notice, setNotice] = useState<string>();
  const [previousRevision, setPreviousRevision] = useState<ProfileRevision>();
  const view = useSettingsView(client, session, enabled);
  const editable = !!capabilities?.desktopAppRoutes;
  const canEdit = enabled && !view.pending && (previousRevision === undefined || previousRevision !== view.settings?.revision);
  const scope = session ? JSON.stringify([session, config?.savedRevision]) : null;
  const lists = useAppRead(client, profileListRequest, scope, { enabled });
  const rules = view.settings?.applicationRules;
  const hasGroupRule = rules?.rules.some(({ route }) => route.kind === 'group') ?? false;
  const wantGroups = enabled && editable && (edit !== null || hasGroupRule);
  const groupRead = useAppRead(client, groupsRequest, scope, { enabled: wantGroups });
  const requests = useAppRead(client, recentRequest, session, { enabled: enabled && editable && edit?.kind === 'add' });
  const list = lists.kind === 'success' && lists.reply.kind === 'profiles' && lists.reply.reply.kind === 'list'
    ? lists.reply.reply.list : undefined;
  const groupRows = groupRead.kind === 'success' && groupRead.reply.kind === 'applicationGroups' ? groupRead.reply.groups : [];
  const choices = list?.profiles.flatMap(({ id, label }) => {
    const groups = groupRows.filter(({ sourceId }) => sourceId === id);
    return groups.length ? [{ id, label, groups }] : [];
  }) ?? [];
  const known = new Set(rules?.rules.flatMap(({ application }) =>
    application.kind === 'desktopProgram' ? [applicationKey(application.applicationId)] : []));
  const catalog = requests.kind === 'success' && requests.reply.kind === 'records' && requests.reply.reply.kind === 'page'
    ? [...new Set(requests.reply.reply.page.rows.flatMap((row) => row.kind === 'connection' && row.applicationId
      && !known.has(applicationKey(row.applicationId)) ? [row.applicationId] : []))] : [];
  const back = params.get('from') === 'home' ? { to: '/home', label: '仪表盘' } : { to: '/settings/applications', label: '应用代理' };
  const pendingApply = !!config?.savedRevision
    && config.savedRevision !== (config.runningRevision ?? config.latestApply?.savedRevision)
    && !!list?.enabledIds.length;

  function label(route: ApplicationRoute) {
    if (route.kind !== 'group') return route.kind === 'profile' ? '跟随配置规则' : actions[route.kind];
    const targets = route.target.kind === 'manual' ? [route.target.candidate] : route.target.candidates;
    const applicable = list?.enabledIds;
    const unknown = groupRead.kind !== 'success';
    const usable = targets.some(({ group }) => applicable?.includes(group.sourceId)
      && (unknown || groupRows.some((option) => groupKey(option) === groupKey(group))));
    return targets.map(({ group }) => {
      const source = list?.profiles.find(({ id }) => id === group.sourceId);
      return `${source?.label ?? '原配置'} › ${group.name}`;
    }).join('、') + (list && !usable ? ' · 目标不可用，应用后按拒绝处理' : '');
  }

  function open(next: Draft) {
    if (!view.settings || !canEdit) return;
    view.clearError();
    setError(undefined);
    setNotice(undefined);
    setEdit({ ...next, revision: view.settings.revision });
  }

  async function update(next?: ApplicationRule) {
    if (!rules || !edit) return;
    if (view.settings?.revision !== edit.revision) {
      setError('规则已更新，请关闭此窗口后重新打开。');
      return;
    }
    setError(undefined);
    const selected = [...rules.rules];
    if (edit.kind === 'change') {
      const expected = identity(edit.rule.application);
      const index = selected.findIndex(({ application }) => application.kind === edit.rule.application.kind
        && identity(application) === expected);
      if (index === -1) {
        setError('此规则已移除。');
        return;
      }
      selected.splice(index, 1, ...(next ? [next] : []));
    } else if (next) {
      selected.push(next);
    }
    const receipt = await view.save({ applicationRules: { ...rules, rules: selected } });
    if (receipt) {
      setPreviousRevision(receipt.savedRevision !== edit.revision ? edit.revision : undefined);
      setNotice(receipt.effect === 'draftOnly' ? '已保存 · 待应用' : '已保存');
      setEdit(null);
    }
  }

  return (
    <>
      <PageTitle back={back} actions={editable && rules && (
        <Button variant="icon" aria-label="添加应用" disabled={!canEdit} onClick={() => open({ kind: 'add' })}>
          <Plus aria-hidden="true" />
        </Button>
      )}>应用与分流</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection>
          <IosGroupTile label="默认方式"
            detail={rules ? label(rules.defaultRoute) : view.read.kind === 'loading' ? '正在读取规则' : '规则暂不可用'} />
        </IosGroupedSection>
        {notice && <p className="ios-detail" role="status">{notice}</p>}
        {pendingApply && <IosGroupedSection>
          <IosGroupLink to="/profiles?from=rules" label="应用已保存的配置"
            detail="检查待应用的配置并确认。" />
        </IosGroupedSection>}
        <IosGroupedSection {...(rules ? { title: applicationRuleCountLabel(rules.rules.length) ?? '' } : {})}>
          {rules?.rules.map((rule) => {
            const id = identity(rule.application);
            const title = applicationName(id);
            const detail = label(rule.route);
            return editable && rule.application.kind === 'desktopProgram' ? (
              <button type="button" className="ios-tile ios-interactive w-full" key={`${rule.application.kind}:${id}`}
                disabled={!canEdit} onClick={() => open({ kind: 'change', rule })}>
                <span className="ios-tile-label text-left">
                  <strong className="block">{title}</strong>
                  <span className="ios-detail block">{detail}</span>
                </span>
                <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
              </button>
            ) : <IosGroupTile key={`${rule.application.kind}:${id}`} label={title} detail={detail} />;
          })}
          {editable && rules?.rules.length === 0 && <IosGroupTile label="暂无例外规则" />}
          {!editable && <IosGroupTile label="当前宿主暂不支持编辑应用分流" />}
          {view.read.kind === 'error' && editable && <IosGroupTile label="无法读取应用规则"
            trailing={<Button variant="plain" onClick={view.reload}>重新读取</Button>} />}
        </IosGroupedSection>
        <IosGroupedSection title="网络覆写">
          <IosGroupTile label="允许局域网" trailing={settingLabel(view.settings?.network.overrides?.allowLan)} />
          <IosGroupTile label="IPv6" trailing={settingLabel(view.settings?.network.overrides?.ipv6)} />
        </IosGroupedSection>
        <p className="ios-detail px-3">应用规则在规则模式下生效。单次请求的实际出口见
          <Link className="text-accent underline" to="/records?feed=recent">请求记录</Link>。
        </p>
      </div>
      {edit && <RuleEditor client={client} edit={edit} choices={choices} known={known} catalog={catalog}
        pending={view.pending} loading={groupRead.kind === 'loading'}
        error={error ?? view.error} onSave={(rule) => void update(rule)} onRemove={() => void update()}
        onClose={() => { if (!view.pending) setEdit(null); }} />}
    </>
  );
}

