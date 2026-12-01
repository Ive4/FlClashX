import { AppWindow, Check, FileDown, FileUp, ListFilter, Plus, RefreshCw, ShieldCheck } from 'lucide-react';
import { useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { Switch } from './components/switch';
import { PageTitle } from './AppShell';
import { appCatalog, hasPackages, hasProcessRules, proxyGroups, type AppEntry, type AppRule, type Profile, type RouteChoice, type UiPlatform } from './sample-data';
import { ActionMenu, ActionRow, ConfirmSheet, FormSheet, IconAction, SearchBox, Segments, ToggleRow, field, homeBack, settingsBack, textValue } from './view';

const packageModes = ['所有应用', '允许名单', '排除名单'] as const;
const matchModes = ['进程名称', '可执行文件路径'] as const;
type CaptureMode = typeof packageModes[number];
type MatchMode = typeof matchModes[number];
export type AccessView = { mode: CaptureMode; apps: string[]; lookup: boolean; match: MatchMode };

const accessBack = { to: '/settings/applications', label: '应用代理' };
const routeOptions = { follow: '配置规则', direct: '直连', reject: '拒绝', group: '指定策略组' };

function AppIcon({ app }: { app: AppEntry }) {
  return <span className="ui-app-icon" style={{ backgroundColor: app.color }}
    aria-hidden="true">{[...app.name].slice(0, 1).join('')}</span>;
}

export function ruleCountLabel(count: number) {
  return count ? `${count} 条规则` : '跟随默认规则';
}

function routeLabel(route: RouteChoice, profiles: Profile[]) {
  if (route.kind === 'follow') return '跟随配置规则';
  if (route.kind !== 'group') return routeOptions[route.kind];
  const group = proxyGroups.find(({ id }) => id === route.group);
  const profile = profiles.find(({ id }) => id === group?.profile);
  return group ? `${profile?.name ?? '已移除配置'} › ${group.name}` : '策略组不可用';
}

function editableRules(platform: UiPlatform) {
  return hasPackages(platform) || hasProcessRules(platform);
}

export function ApplicationProxy({ platform, rules, access }: { platform: UiPlatform; rules: AppRule[]; access: AccessView }) {
  const packages = hasPackages(platform);
  const processes = hasProcessRules(platform);

  return (
    <>
      <PageTitle back={settingsBack}>应用代理</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="应用接管">
          {packages && <IosGroupLink to="/settings/access-list" icon={AppWindow} label="接管范围"
            detail={access.mode} trailing={access.mode === '所有应用' ? undefined : <span className="ios-detail">{access.apps.length} 个应用</span>} />}
          {processes && <IosGroupLink to="/settings/access-list" icon={AppWindow} label="桌面进程匹配"
            detail={access.match} trailing={<span className="ios-detail">{access.apps.length} 个应用</span>} />}
          {packages && <IosGroupTile label="生效条件" detail="VPN 接管启用后使用。变更名单需要重新连接。" />}
          {processes && <IosGroupTile label="生效条件" detail="开启虚拟网卡后可应用桌面接管范围。完整路径优先于同名进程。" />}
          {platform === 'managed-ios' && <>
            <IosGroupTile icon={ShieldCheck} label="受管应用 VPN" detail="由设备管理配置下发应用范围。" />
            <IosGroupTile label="匹配方式" detail="Bundle ID" />
          </>}
          {!packages && !processes && platform !== 'managed-ios' && <IosGroupTile label="应用接管" detail="当前平台无可编辑的应用接管范围。" />}
        </IosGroupedSection>
        <IosGroupedSection title="应用分流">
          <IosGroupLink to="/settings/application-rules" label="应用与分流" icon={ListFilter}
            trailing={<span className="ios-detail overview-value">{editableRules(platform) ? ruleCountLabel(rules.length) : '默认规则'}</span>} />
        </IosGroupedSection>
      </div>
    </>
  );
}

export function AccessList({ platform, saved, save }: { platform: UiPlatform; saved: AccessView; save: (access: AccessView) => void }) {
  const [draft, setDraft] = useState(saved);
  const [query, setQuery] = useState('');
  const [notice, setNotice] = useState<string>();
  const [menu, setMenu] = useState<'actions' | 'import' | 'export' | 'path' | 'permission' | null>(null);
  const packages = hasPackages(platform);
  const matched = appCatalog.filter((app) => `${app.name} ${packages ? app.packageName : app.executable}`
    .toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));
  const changed = draft !== saved;
  const close = () => setMenu(null);

  if (!editableRules(platform)) return (
    <>
      <PageTitle back={accessBack}>接管范围</PageTitle>
      <IosGroupedSection><IosGroupTile label="应用名单" detail="当前平台无可编辑的名单。" /></IosGroupedSection>
    </>
  );

  function setApp(id: string, checked: boolean) {
    setDraft({ ...draft, apps: checked ? [...draft.apps, id] : draft.apps.filter((item) => item !== id) });
    setNotice(undefined);
  }

  return (
    <>
      <PageTitle back={accessBack} actions={<IconAction icon={ListFilter} label="应用名单更多操作" onClick={() => setMenu('actions')} />}>
        {packages ? '接管范围' : '桌面进程匹配'}
      </PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title={packages ? '名单模式' : '匹配方式'}>
          <div className="ui-inset-card">
            {packages ? <Segments label="名单模式" options={packageModes} value={draft.mode} change={(mode) => setDraft({ ...draft, mode })} />
              : <Segments label="匹配方式" options={matchModes} value={draft.match} change={(match) => setDraft({ ...draft, match })} />}
          </div>
          <ToggleRow label="查找进程" checked={draft.lookup} change={(lookup) => setDraft({ ...draft, lookup })} />
          {platform === 'android' && <ActionRow label="读取应用目录权限" value="待授权" onClick={() => setMenu('permission')} />}
          {!packages && <ActionRow label="添加可执行文件路径" icon={Plus} onClick={() => setMenu('path')} />}
        </IosGroupedSection>
        <div className="ui-search-actions">
          <SearchBox label="搜索应用" value={query} change={setQuery} />
          <IconAction icon={RefreshCw} label="刷新应用列表" onClick={() => setNotice('已显示示例应用列表')} />
        </div>
        <IosGroupedSection title={packages ? '已识别的应用' : '近期进程'}>
          {matched.length ? matched.map((app) => (
            <div key={app.id} className="ios-tile">
              <AppIcon app={app} />
              <span className="ios-tile-label">
                <span className="block font-medium">{app.name}</span>
                <span className="ios-detail block wrap-anywhere">{packages ? app.packageName
                  : draft.match === '进程名称' ? app.executable : `C:\\Apps\\${app.executable}`}</span>
              </span>
              <Switch aria-label={`接管${app.name}`} checked={draft.apps.includes(app.id)}
                onCheckedChange={(checked) => setApp(app.id, checked)} />
            </div>
          )) : <IosGroupTile label="没有匹配的应用" />}
        </IosGroupedSection>
        {notice && <p role="status" className="ios-detail">{notice}</p>}
        <div className="ui-form-actions">
          <Button type="button" variant="plain" disabled={!changed} onClick={() => { setDraft(saved); setNotice(undefined); }}>取消更改</Button>
          <Button type="button" disabled={!changed} onClick={() => {
            save(draft);
            setNotice(packages ? '待重新连接 · 示例' : '待应用 · 示例');
          }}>保存名单</Button>
        </div>
      </div>
      {menu === 'actions' && <ActionMenu title="应用名单" close={close} options={[
        { label: '选择当前结果', action: () => { setDraft({ ...draft, apps: [...new Set([...draft.apps, ...matched.map(({ id }) => id)])] }); close(); } },
        { label: '清空选择', action: () => { setDraft({ ...draft, apps: [] }); close(); } },
        ...(platform === 'android' ? [{ label: '智能选择', action: () => { setDraft({ ...draft, apps: ['wecom', 'telegram'] }); close(); } }] : []),
        { label: '导入名单', action: () => setMenu('import') },
        { label: '导出名单', action: () => setMenu('export') },
      ]} />}
      {menu === 'import' && <FormSheet title="导入名单" close={close} action="导入"
        groups={[{ title: '应用标识', fields: [field('entries', packages ? '包名列表' : '进程列表', '', 'multiline')] }]}
        save={() => { setDraft({ ...draft, apps: ['wecom', 'telegram'] }); setNotice('导入名单反馈示例'); close(); }} />}
      {menu === 'export' && <IosSheet title="导出名单" onClose={close}>
        <textarea className="ios-field ui-code" aria-label="名单预览" readOnly rows={7}
          value={appCatalog.filter(({ id }) => draft.apps.includes(id)).map((app) => packages ? app.packageName : app.executable).join('\n')} />
        <Button className="mt-3" type="button" onClick={() => { setNotice('导出名单反馈示例'); close(); }}>导出</Button>
      </IosSheet>}
      {menu === 'path' && <FormSheet title="添加可执行文件路径" close={close}
        groups={[{ title: '应用', fields: [field('name', '应用名称'), field('path', '可执行文件路径', 'C:\\Apps\\Application.exe')] }]}
        save={() => { setNotice('添加路径后的反馈示例'); close(); }} />}
      {menu === 'permission' && <ConfirmSheet title="读取应用目录" action="允许" close={close}
        confirm={() => { setNotice('授权完成 · 示例'); close(); }}>读取应用目录需要系统授权。</ConfirmSheet>}
    </>
  );
}

function RuleEditor({ rule, configured, profiles, enabled, close, save, remove }: {
  rule: AppRule | null; configured: AppRule[]; profiles: Profile[]; enabled: string[];
  close: () => void; save: (rule: AppRule) => void; remove: () => void;
}) {
  const [app, setApp] = useState(rule?.app ?? null);
  const [choice, setChoice] = useState<RouteChoice['kind']>(rule?.route.kind ?? 'follow');
  const [group, setGroup] = useState(rule?.route.kind === 'group' ? rule.route.group : '');
  const [query, setQuery] = useState('');
  const [removeOpen, setRemoveOpen] = useState(false);
  const picked = configured.map(({ app }) => app.id);
  const catalog = appCatalog.filter((item) => !picked.includes(item.id))
    .filter((item) => `${item.name} ${item.packageName} ${item.executable}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));
  const candidates = proxyGroups.filter(({ profile }) => enabled.includes(profile));
  const selectedGroup = proxyGroups.find(({ id }) => id === group);
  const availableGroup = candidates.some(({ id }) => id === group);
  const title = removeOpen ? '移除规则' : rule ? `编辑${rule.app.name}` : '添加应用';

  function submit() {
    if (!app || (choice === 'group' && !availableGroup)) return;
    save({ app, route: choice === 'group' ? { kind: 'group', group } : { kind: choice } });
  }

  return (
    <IosSheet title={title} onClose={close}>
      {removeOpen ? (
        <>
          <p className="text-muted">移除后，{rule?.app.name}将跟随默认规则。</p>
          <div className="ui-form-actions">
            <Button type="button" variant="plain" onClick={() => setRemoveOpen(false)}>取消</Button>
            <Button type="button" variant="outline" className="text-error" onClick={remove}>确认移除</Button>
          </div>
        </>
      ) : !app ? (
        <div className="ios-stack">
          <SearchBox label="搜索应用" value={query} change={setQuery} />
          <IosGroupedSection title="可添加的应用">
            {catalog.length ? catalog.map((item) => <ActionRow key={item.id} label={item.name} detail={item.packageName}
              onClick={() => setApp(item)} />) : <IosGroupTile label="没有匹配的应用" />}
          </IosGroupedSection>
          <Button type="button" variant="plain" onClick={close}>取消</Button>
        </div>
      ) : (
        <form className="ios-stack" onSubmit={(event) => { event.preventDefault(); submit(); }}>
          <IosGroupedSection>
            <div className="ios-tile">
              <AppIcon app={app} />
              <span className="ios-tile-label font-medium">{app.name}</span>
              {!rule && <Button variant="plain" type="button" onClick={() => setApp(null)}>更换</Button>}
            </div>
            <label className="ui-field-row">
              <span className="font-medium">分流方式</span>
              <select className="ios-field" value={choice} onChange={(event) => {
                const value = event.target.value;
                if (value === 'follow' || value === 'direct' || value === 'reject' || value === 'group') setChoice(value);
              }}>
                {Object.entries(routeOptions).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
              </select>
            </label>
            {choice === 'group' && <>
              <label className="ui-field-row">
                <span className="font-medium">策略组</span>
                <select className="ios-field" value={group} onChange={(event) => setGroup(event.target.value)}>
                  <option value="" disabled>选择策略组</option>
                  {selectedGroup && !availableGroup && <option value={group} disabled>{selectedGroup.name} · 配置已停用</option>}
                  {profiles.filter(({ id }) => enabled.includes(id)).map((profile) => (
                    <optgroup label={profile.name} key={profile.id}>
                      {candidates.filter(({ profile: id }) => id === profile.id).map((item) =>
                        <option value={item.id} key={item.id}>{item.name}</option>)}
                    </optgroup>
                  ))}
                </select>
              </label>
              {!availableGroup && group && <p className="ios-tile text-warning">请重新选择可用策略组。</p>}
            </>}
          </IosGroupedSection>
          <div className="ui-form-actions">
            {rule && <Button type="button" className="mr-auto text-error" variant="plain" onClick={() => setRemoveOpen(true)}>移除规则</Button>}
            <Button type="button" variant="plain" onClick={close}>取消</Button>
            <Button type="submit" disabled={choice === 'group' && !availableGroup}>保存</Button>
          </div>
        </form>
      )}
    </IosSheet>
  );
}

export function ApplicationRules({ platform, rules, profiles, enabled, applied, update }: {
  platform: UiPlatform; rules: AppRule[]; profiles: Profile[]; enabled: string[]; applied: string[]; update: (rules: AppRule[]) => void;
}) {
  const [params] = useSearchParams();
  const [editor, setEditor] = useState<{ rule: AppRule | null } | null>(null);
  const [notice, setNotice] = useState<string>();
  const back = params.get('from') === 'home' ? homeBack : accessBack;
  const canEdit = editableRules(platform);
  function edit(rule: AppRule | null) {
    setNotice(undefined);
    setEditor({ rule });
  }

  return (
    <>
      <PageTitle back={back} actions={canEdit && <IconAction icon={Plus} label="添加应用" onClick={() => edit(null)} />}>应用与分流</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection>
          <IosGroupTile label="默认方式" trailing={<span className="ios-detail text-right">跟随配置规则</span>} />
        </IosGroupedSection>
        {notice && <p className="ios-detail" role="status">{notice}</p>}
        <IosGroupedSection title={canEdit ? ruleCountLabel(rules.length) : '应用例外'}>
          {canEdit && rules.length ? rules.map((rule) => {
            const groupId = rule.route.kind === 'group' ? rule.route.group : undefined;
            const group = proxyGroups.find(({ id }) => id === groupId);
            const unavailable = !!groupId && (!group || !enabled.includes(group.profile));
            const detail = unavailable ? group && applied.includes(group.profile)
              ? '待应用 · 配置停用后目标不可用' : '目标配置已停用' : undefined;
            return <ActionRow key={rule.app.id} icon={Check} label={rule.app.name}
              detail={detail} value={routeLabel(rule.route, profiles)} onClick={() => edit(rule)} />;
          }) : <IosGroupTile label={canEdit ? '暂无应用例外' : '当前平台无可编辑的应用例外'} />}
          {canEdit && <ActionRow label="添加应用" icon={Plus} onClick={() => edit(null)} />}
        </IosGroupedSection>
        <p className="ios-detail">这里显示预设策略。单次请求的实际出口见 <Link className="text-accent underline" to="/settings/records/recent?from=rules">请求记录</Link>。</p>
      </div>
      {editor && <RuleEditor rule={editor.rule} configured={rules} profiles={profiles} enabled={enabled}
        close={() => setEditor(null)}
        save={(next) => {
          update(editor.rule ? rules.map((rule) => rule.app.id === next.app.id ? next : rule) : [...rules, next]);
          setEditor(null);
          setNotice('已保存 · 示例');
        }}
        remove={() => {
          update(rules.filter((rule) => rule.app.id !== editor.rule?.app.id));
          setEditor(null);
          setNotice('已移除例外 · 示例');
        }} />}
    </>
  );
}
