import { ChevronDown, ChevronRight, Globe, Pencil, Plus, ShieldCheck, SlidersHorizontal } from 'lucide-react';
import { memo, type ReactNode, useState } from 'react';
import { Link } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { ApplyReceipt, AppSnapshot, NodeRef, ReadRequest } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink, IosGroupTile, LatencyBadge } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';
import { ProfilePicker, profileListRequest } from '../profiles/ProfilePicker';
import { currentProfileId, skippedProfileIssues } from '../profiles/profile-activation';
import { outboundLabel } from '../records/connection-outbound';
import { applicationRuleCountLabel, ModeTile, TunTile, useSettingsView } from '../settings/SettingsControls';
import { PageTitle } from '../shell/AppShell';
import { connectionConfigIssue } from '../shell/errors';
import type { RuntimeFeed } from '../shell/runtime-feed';
import { useAppRead } from '../shell/use-app-read';
import { ConnectionHero, ConnectionToggle } from './ConnectionHero';
import { connectionState, modeLabels, takeoverStatusLabels } from './connection-state';
import { NetworkOverview } from './DashboardCards';
import { DashboardLayout, readDashboardLayout, saveDashboardLayout, type DashboardCard } from './DashboardLayout';
import { TrafficCard } from './TrafficCard';
import type { ConnectionActions } from './use-connection';

const runtimeRequest = { kind: 'runtime', query: { kind: 'detail' } } satisfies ReadRequest;
const recentRequest = {
  kind: 'records',
  query: { kind: 'page', query: { feed: 'recent', limit: 3, sort: 'newest', filters: {}, cursor: null } },
} satisfies ReadRequest;

function ConnectionCard({
  snapshot, connection, enabled, localProxy, route, profilePicker, tunControl, setup, onOpenPicker,
}: {
  snapshot: AppSnapshot; connection: ConnectionActions; enabled: boolean; localProxy: string | undefined;
  route: { to: string; label: string }; profilePicker: ReactNode; tunControl: ReactNode;
  setup: 'import' | 'select' | 'apply' | undefined; onOpenPicker: () => void;
}) {
  const [systemProxy, setSystemProxy] = useState(false);
  const [takeoverOpen, setTakeoverOpen] = useState(false);
  const status = connectionState(snapshot);
  const { permission } = status;
  const { phase, config } = snapshot.state;
  const configured = config.primaryProfile !== null || config.runningRevision !== null;
  const stopping = phase.kind === 'stopping' || connection.pending === 'stop';
  const requestingStart = !status.active && connection.pending === 'start';
  const canStop = status.active || requestingStart || phase.kind === 'suspended';
  const portConflict = !connection.pending && !canStop && (connection.portConflict ?? (
    phase.kind === 'failed' && phase.error.code === 'port_in_use' ? phase.error.port_conflict : null
  ));
  const suggestedPort = portConflict ? portConflict.suggestedPort : null;
  const configIssue = !connection.pending && !canStop && (connection.configIssue
    ?? (phase.kind === 'failed' ? connectionConfigIssue(phase.error) : undefined));
  const checked = status.connected || status.localOnly;
  const needsStopButton = canStop && !checked;
  const canToggle = enabled && !stopping && !needsStopButton && (checked || connection.pending !== 'permission');
  const showSwitch = configured || canStop || stopping;
  const offerSystemProxy = snapshot.capabilities.systemProxy && configured && !canStop && !stopping;
  const { core, takeover } = snapshot.state;
  const activeMethods = [
    takeover.systemProxy === 'on' && '系统代理',
    takeover.tun === 'on' && '虚拟网卡',
    takeover.vpn === 'on' && 'VPN',
  ].filter(Boolean).join('、');
  const protectedSystem = enabled && phase.kind === 'running' && core.status === 'ready' && core.mode !== 'direct'
    && (takeover.tun === 'on' || takeover.vpn === 'on');
  const title = status.title === '已连接'
    ? protectedSystem ? '已保护 · 运行中'
      : core.mode === 'direct' ? '直连模式 · 运行中'
        : takeover.systemProxy === 'on' ? '系统代理已开启' : '网络接管已开启'
    : status.title === '已断开' ? '未连接' : status.title;
  return (
    <ConnectionHero
      tone={status.tone}
      status={title}
      route={route}
      control={showSwitch ? (
          <ConnectionToggle
            active={checked}
            disabled={!canToggle}
            onChange={(running) => void connection.setRunning(running, offerSystemProxy && systemProxy)}
          />
        ) : setup === 'import' ? (
          <Button asChild variant="plain">
            <Link to="/profiles/import"><Plus className="size-4" aria-hidden="true" />添加订阅</Link>
          </Button>
        ) : setup && (
          <Button variant="plain" aria-haspopup="dialog" disabled={!enabled} onClick={onOpenPicker}>
            {setup === 'apply' ? '应用配置' : '选择订阅'}
          </Button>
        )}
      config={profilePicker}
      mode={modeLabels[core.mode]}
      note={status.detail !== modeLabels[core.mode] && !configIssue && !(portConflict && connection.error)
        && <span className="ios-detail" role={portConflict ? 'alert' : undefined}>{status.detail}</span>}
    >
      {(snapshot.capabilities.systemProxy || tunControl) && <>
        <button type="button" className="ui-takeover-entry" aria-haspopup="dialog"
          aria-expanded={takeoverOpen} onClick={() => setTakeoverOpen(true)}>
          <SlidersHorizontal aria-hidden="true" />
          <span>流量接管</span>
          <span className="ios-detail">{activeMethods || '未接管'}</span>
          <ChevronRight aria-hidden="true" />
        </button>
        {takeoverOpen && <IosSheet title="流量接管" onClose={() => setTakeoverOpen(false)}>
          <div className="ios-list ui-takeover-options">
            {snapshot.capabilities.systemProxy && <IosGroupTile icon={Globe} label="系统代理"
              detail={offerSystemProxy ? '连接时为遵循系统代理的应用启用。'
                : !configured ? '应用配置后可启用。' : `当前${takeoverStatusLabels[takeover.systemProxy]}，断开后可更改。`}
              trailing={<Switch aria-label="使用 Windows 系统代理" disabled={!enabled || !offerSystemProxy}
                checked={offerSystemProxy ? systemProxy : takeover.systemProxy === 'on'} onCheckedChange={setSystemProxy} />}
            />}
            {tunControl}
          </div>
        </IosSheet>}
      </>}
      {enabled && status.localOnly && localProxy && (
        <div className="space-y-1">
          <p>HTTP / SOCKS5 <code className="select-all">{localProxy}</code></p>
          <p className="ios-detail">在需要代理的应用中填写此地址。</p>
        </div>
      )}
      {(!configured || stopping || needsStopButton || permission || connection.error || portConflict || configIssue) && (
        <div className="flex flex-wrap items-center gap-2">
          {!configured && setup === 'import' && <p className="ios-detail w-full">导入一份配置即可连接。</p>}
          {!configured && setup === 'select' && <p className="ios-detail w-full">选择订阅并应用后即可连接。</p>}
          {requestingStart && <p className="ios-detail w-full" role="status">正在请求连接</p>}
          {connection.pending === 'stop' && phase.kind !== 'stopping' && (
            <p className="ios-detail w-full" role="status">正在请求停止</p>
          )}
          {(configIssue || connection.error) && (
            <p className="w-full text-error" role="alert">{configIssue ? configIssue.detail : connection.error}</p>
          )}
          {enabled && configIssue && (
            <Button asChild variant="outline"><Link to={configIssue.to}>{configIssue.label}</Link></Button>
          )}
          {enabled && portConflict && (<>
            <p className="ios-detail w-full">
              {suggestedPort ? '备用端口仅用于本次连接。' : '未找到可用的备用端口。请释放占用的端口，或手动设置其他端口。'}
            </p>
            {!!suggestedPort && <Button onClick={() => void connection.retryWithPort(suggestedPort, systemProxy)}>
              改用 {suggestedPort} 并重试
            </Button>}
            <Button asChild variant="outline"><Link to="/settings/network">手动设置端口</Link></Button>
          </>)}
          {needsStopButton && (
            <Button variant="outline" disabled={!enabled || stopping} onClick={() => void connection.setRunning(false)}>
              停止
            </Button>
          )}
          {permission && (
            <Button
              variant="outline"
              disabled={!enabled || stopping || connection.pending === 'permission'}
              onClick={() => void connection.openPermission(permission)}
            >
              检查授权
            </Button>
          )}
        </div>
      )}
    </ConnectionHero>
  );
}

function nodeLabel(name: string) {
  return name === 'DIRECT' ? '直连' : name;
}

const ExitRow = memo(function ExitRow({ node, delay }: { node: NodeRef; delay: number | null }) {
  const { group, name } = node;
  return (
    <IosGroupLink
      to={nodeGroupPath(group)}
      className="ios-wrapping-tile"
      label={`已选节点 · ${group.name}`}
      detail={nodeLabel(name)}
      trailing={<LatencyBadge delay={delay} />}
    />
  );
});

const RecentRecords = memo(function RecentRecords({ result }: { result: ReturnType<typeof useAppRead> }) {
  const page = result.kind === 'success' && result.reply.kind === 'records' && result.reply.reply.kind === 'page'
    ? result.reply.reply.page
    : null;
  const rows = page?.rows.filter((row) => row.kind === 'connection').slice(0, 3) ?? [];
  const emptyLabel = result.kind === 'loading' ? '正在读取连接记录'
    : result.kind === 'idle' || result.kind === 'error' || page?.completeness === 'unavailable' ? '连接记录暂不可用'
      : '暂无连接记录';

  return (
    <IosGroupedSection title="最近连接">
      {rows.length ? (
        <ul className="ios-list">
          {rows.map((row) => (
            <li key={row.id}>
              <Link className="ios-tile ios-interactive" to={`/records/${encodeURIComponent(row.id)}`}>
                <Globe className="size-4 shrink-0 text-muted" aria-hidden="true" />
                <strong className="min-w-0 flex-1 font-medium wrap-anywhere">{row.destination}</strong>
                <span className="ios-detail max-w-[34%] text-right">{outboundLabel(row)}</span>
                <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
              </Link>
            </li>
          ))}
        </ul>
      ) : <p className="ios-tile text-muted">{emptyLabel}</p>}
      {page?.completeness === 'partial' && <p className="ios-tile text-muted">仅显示已采集的记录</p>}
    </IosGroupedSection>
  );
});

function knownExit(snapshot: AppSnapshot | null): NodeRef | undefined {
  if (snapshot?.state.core.status !== 'ready' || snapshot.state.core.mode === 'direct') return undefined;
  const { config, core } = snapshot.state;
  const [node] = core.selectedNodes;
  return core.selectedNodes.length === 1 && node && config.primaryProfile === node.group.sourceId
    && config.activeSourceIds.includes(node.group.sourceId) ? node : undefined;
}

function nodeGroupPath({ sourceId, name }: NodeRef['group']) {
  return `/nodes?${new URLSearchParams({ source: sourceId, group: name, from: 'home' })}`;
}

export function HomePage({
  client, feed, connection, retry, reconnect, onTunReconnect,
}: {
  client: AppClient; feed: RuntimeFeed; connection: ConnectionActions; retry: () => void;
  reconnect: ApplyReceipt | undefined; onTunReconnect: (receipt: ApplyReceipt | undefined) => void;
}) {
  const [pickerOpen, setPickerOpen] = useState(false);
  const [layoutOpen, setLayoutOpen] = useState(false);
  const [layout, setLayout] = useState(readDashboardLayout);
  const [profileReads, setProfileReads] = useState(0);
  const { snapshot, samples } = feed;
  const config = snapshot?.state.config;
  const core = snapshot?.state.core;
  const capabilities = snapshot?.capabilities;
  const node = knownExit(snapshot);
  const session = snapshot?.cursor.sessionId ?? null;
  const enabled = feed.kind === 'live';
  const supportsApplicationRoutes = capabilities?.desktopAppRoutes || capabilities?.androidPackageLists
    || capabilities?.managedPerAppVpn;
  const rulesPath = '/settings/rules?from=home';
  const showControls = layout.includes('controls');
  const { settings } = useSettingsView(client, session, enabled && layout.includes('overview') && !!supportsApplicationRoutes);
  const listening = snapshot?.state.phase.kind === 'running' && snapshot.state.takeover.localListener === 'on';
  const runtimeScope = session && (node || listening) ? JSON.stringify([session, config?.runningRevision, node]) : null;
  const profileScope = session ? JSON.stringify([session, config?.savedRevision, config?.runningRevision]) : null;
  const runtime = useAppRead(client, runtimeRequest, runtimeScope, { enabled, interval: 15_000 });
  const profiles = useAppRead(client, profileListRequest, profileScope, { enabled, refresh: profileReads });
  const recent = useAppRead(client, recentRequest, session, { enabled, interval: 15_000 });
  const detail = runtime.kind === 'success' && runtime.reply.kind === 'runtime' ? runtime.reply.detail : null;
  const localProxy = listening && detail?.state.config.runningRevision === config?.runningRevision
    ? detail?.localProxy ?? undefined : undefined;
  const delay = node && detail && detail.state.config.runningRevision === config?.runningRevision
    ? detail.groups.find(({ group }) => group.sourceId === node.group.sourceId && group.name === node.group.name)
      ?.nodes.find((sample) => sample.node.name === node.name)?.delayMs ?? null
    : null;
  const list = profiles.kind === 'success' && profiles.reply.kind === 'profiles' && profiles.reply.reply.kind === 'list'
    ? profiles.reply.reply.list : null;
  const setup = list?.enabledIds.length ? 'apply' : list?.profiles.length ? 'select'
    : profiles.kind === 'loading' ? undefined : 'import';
  const activeId = currentProfileId(config);
  const pickerId = config?.runningRevision ? activeId : config?.primaryProfile;
  const picked = list?.profiles.find((profile) => profile.id === pickerId);
  const profileLabel = picked?.label ?? (pickerId
    ? (profiles.kind === 'loading' ? '正在读取订阅' : '当前订阅')
    : '切换订阅');
  const activeIds = config?.activeSourceIds ?? [];
  const activeName = list?.profiles.find((profile) => profile.id === activeId)?.label;
  const extraProfiles = activeIds.length - 1;
  const activeLabel = activeId
    ? `${activeName ?? '当前配置'}${extraProfiles > 0 ? ` +${extraProfiles}` : ''}` : '暂无生效配置';
  const ruleLabel = applicationRuleCountLabel(settings?.applicationRules.rules.length) ?? '查看分流';
  const route = core?.status !== 'ready' ? { to: '/nodes', label: '暂无运行节点' }
    : core.mode === 'rule' ? {
      to: supportsApplicationRoutes ? rulesPath : '/nodes',
      label: '按规则分流',
    } : {
      to: node ? nodeGroupPath(node.group) : '/nodes',
      label: node ? nodeLabel(node.name) : core.mode === 'direct' ? '直连' : '查看代理组',
    };
  const latestApply = config?.latestApply;
  const runningRevision = config?.runningRevision;
  const applyIssues = latestApply?.issues.length;
  const appliedWithIssues = !!applyIssues && latestApply.savedRevision === latestApply.runningRevision
    && (!runningRevision || runningRevision === latestApply.runningRevision);
  const skippedProfiles = appliedWithIssues && skippedProfileIssues(latestApply).size > 0;
  const appliedRevision = runningRevision ?? latestApply?.savedRevision;
  const hasPendingDraft = !!config?.savedRevision && (appliedRevision
    ? config.savedRevision !== appliedRevision
    : !!list?.enabledIds.length);
  let applyStatus = '配置已保存，待应用';
  if (skippedProfiles) applyStatus = runningRevision ? '部分订阅未生效' : '上次连接跳过了部分订阅';
  else if (appliedWithIssues) applyStatus = runningRevision ? '配置已应用，有警告' : '上次应用有警告';
  else if (applyIssues) applyStatus = runningRevision ? '当前沿用上次成功' : '配置未能生效';

  function updateLayout(cards: DashboardCard[]) {
    saveDashboardLayout(cards);
    setLayout(cards);
    setLayoutOpen(false);
  }

  return (
    <>
      <PageTitle actions={<>
        <Button variant="icon" className="dashboard-action" aria-label="编辑仪表盘" title="编辑仪表盘"
          aria-haspopup="dialog" aria-expanded={layoutOpen} onClick={() => setLayoutOpen(true)}>
          <Pencil className="size-5" aria-hidden="true" />
        </Button>
        <Button asChild variant="icon" className="dashboard-action">
          <Link to="/records?feed=logs" aria-label="查看连接诊断" title="查看连接诊断">
            <ShieldCheck className="size-5" aria-hidden="true" />
          </Link>
        </Button>
      </>}>连接摘要</PageTitle>
      <div className="ios-stack ui-dashboard">
        {feed.kind === 'loading' && <Card className="px-4 py-3"><p role="status">正在读取运行状态</p></Card>}
        {feed.kind === 'offline' && (
          <Card className="space-y-2 px-4 py-3">
            <p className="font-semibold text-error" role="alert">无法连接宿主</p>
            {snapshot && <p className="text-muted">下方为上次读取的运行状态。</p>}
            <Button variant="outline" onClick={retry}>重新读取</Button>
          </Card>
        )}
        {snapshot && (
          <>
            <ConnectionCard snapshot={snapshot} connection={connection} enabled={enabled} localProxy={localProxy}
              route={route} setup={setup} onOpenPicker={() => setPickerOpen(true)}
              tunControl={snapshot.capabilities.tun && <TunTile key={snapshot.cursor.sessionId} client={client}
                session={snapshot.cursor.sessionId} enabled={enabled} supported status={snapshot.state.takeover.tun}
                reconnect={reconnect} onReconnect={onTunReconnect} />}
              profilePicker={
                <Button variant="plain" className="ui-config-picker"
                  aria-label={picked ? `当前订阅，${profileLabel}` : profileLabel}
                  aria-haspopup="dialog" aria-expanded={pickerOpen} onClick={() => setPickerOpen(true)}>
                  <span className="ios-detail">配置</span>
                  <span className="ui-config-name" title={profileLabel}>
                    {profileLabel}<ChevronDown className="size-4 shrink-0" aria-hidden="true" />
                  </span>
                </Button>
              }
            />
            {(!!applyIssues || hasPendingDraft) && (
              <Card className="flex flex-wrap items-center justify-between gap-2 px-4 py-2">
                <div className="py-1">
                  <p className="font-semibold">{applyStatus}</p>
                  {!!applyIssues && config?.runningRevision && snapshot.state.core.status === 'ready' && (
                    <p className="ios-detail">当前连接仍在运行</p>
                  )}
                </div>
                {!!applyIssues && <Button asChild variant="plain">
                  {skippedProfiles ? <Link to="/profiles?from=home">检查订阅</Link> : <Link to="/home/connection">查看错误</Link>}
                </Button>}
              </Card>
            )}
            {layout.map((card) => {
              if (card === 'traffic') return <TrafficCard
                key={`traffic:${session}:${config?.runningRevision}`}
                traffic={snapshot.state.core.status === 'ready' ? snapshot.state.core.traffic : null}
                samples={samples}
              />;
              if (card === 'recent') return <RecentRecords key={card} result={recent} />;
              if (card === 'overview') return <NetworkOverview key={card} config={activeLabel} rules={ruleLabel} rulesPath={rulesPath} />;
              return <ModeTile key={card} dashboard client={client} mode={snapshot.state.core.mode}
                enabled={enabled && core?.status === 'ready'} />;
            })}
            {showControls && node && (
              <IosGroupedSection className="ui-dashboard-section" title="快捷控制">
                <ExitRow node={node} delay={delay} />
              </IosGroupedSection>
            )}
          </>
        )}
      </div>
      {pickerOpen && <ProfilePicker key={session} client={client} list={list} config={config} enabled={enabled}
        onClose={() => setPickerOpen(false)} onSaved={() => setProfileReads((value) => value + 1)}
      />}
      {layoutOpen && <DashboardLayout cards={layout} onSave={updateLayout} onClose={() => setLayoutOpen(false)} />}
    </>
  );
}
