import { Activity, ChevronDown, ChevronRight, Globe, Pencil, Plus, Shield, ShieldCheck } from 'lucide-react';
import { memo, useState } from 'react';
import { Link } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { ApplyReceipt, AppSnapshot, NodeRef, ReadRequest } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink, LatencyBadge, StatusDot } from '../components/ui/ios-grouped';
import { Switch } from '../components/ui/switch';
import { ProfilePicker, profileListRequest } from '../profiles/ProfilePicker';
import { ModeTile, TunTile } from '../settings/SettingsControls';
import { PageTitle } from '../shell/AppShell';
import type { RuntimeFeed } from '../shell/runtime-feed';
import { useAppRead } from '../shell/use-app-read';
import { connectionState } from './connection-state';
import { DashboardLayout, readDashboardLayout, saveDashboardLayout, type DashboardCard } from './DashboardLayout';
import { TrafficCard } from './TrafficCard';
import type { ConnectionActions } from './use-connection';

const runtimeRequest = { kind: 'runtime', query: { kind: 'detail' } } satisfies ReadRequest;
const recentRequest = {
  kind: 'records',
  query: { kind: 'page', query: { feed: 'recent', limit: 3, sort: 'newest', filters: {}, cursor: null } },
} satisfies ReadRequest;

const unscopedExit = { rule: '规则决定出口', global: '查看代理组', direct: '直连' };

function ConnectionCard({
  snapshot, connection, enabled,
}: { snapshot: AppSnapshot; connection: ConnectionActions; enabled: boolean }) {
  const status = connectionState(snapshot);
  const { permission } = status;
  const { phase, config } = snapshot.state;
  const configured = config.primaryProfile !== null || config.runningRevision !== null;
  const stopping = phase.kind === 'stopping' || connection.pending === 'stop';
  const requestingStart = !status.active && connection.pending === 'start';
  const canStop = status.active || requestingStart || phase.kind === 'suspended';
  const needsStopButton = canStop && !status.connected;
  const canToggle = enabled && !stopping && !needsStopButton && (status.connected || connection.pending !== 'permission');
  const showSwitch = configured || canStop || stopping;
  const { core, takeover } = snapshot.state;
  const protectedSystem = enabled && phase.kind === 'running' && core.status === 'ready' && core.mode !== 'direct'
    && (takeover.tun === 'on' || takeover.vpn === 'on');
  const title = status.title === '已连接'
    ? protectedSystem ? '已保护 · 运行中'
      : core.mode === 'direct' ? '直连模式 · 运行中'
        : takeover.systemProxy === 'on' ? '系统代理已开启' : '网络接管已开启'
    : status.title === '已断开' ? '未连接' : status.title;
  const tone = status.title === '已断开' ? 'error' : status.tone;
  const Icon = status.connected ? ShieldCheck : Shield;

  return (
    <Card className="connection-hero space-y-2 p-4">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <Link
          to="/home/connection"
          aria-label={`连接详情，${title}`}
          className="ios-interactive flex min-h-11 min-w-0 flex-1 basis-32 items-center gap-3"
        >
          <span className="hero-icon ios-tone" data-tone={tone}><Icon className="size-5" aria-hidden="true" /></span>
          <span className="min-w-0" role="status">
            <strong className="block text-lg leading-tight font-bold wrap-anywhere">{title}</strong>
            <span className="ios-detail mt-1 block">{status.detail}</span>
            {status.connected && <span className="ios-detail block tabular-nums">运行时长 —</span>}
          </span>
        </Link>
        {showSwitch ? (
          <Switch
            aria-label="连接"
            checked={status.connected}
            disabled={!canToggle}
            onCheckedChange={(running) => void connection.setRunning(running)}
          />
        ) : (
          <Button asChild>
            <Link to="/profiles/import"><Plus className="size-4" aria-hidden="true" />添加订阅</Link>
          </Button>
        )}
      </div>
      {(!configured || stopping || needsStopButton || permission || connection.error) && (
        <div className="flex flex-wrap items-center gap-2">
          {!configured && <p className="ios-detail w-full">导入一份配置即可连接。</p>}
          {requestingStart && <p className="ios-detail w-full" role="status">正在请求连接</p>}
          {connection.pending === 'stop' && phase.kind !== 'stopping' && (
            <p className="ios-detail w-full" role="status">正在请求停止</p>
          )}
          {connection.error && <p className="w-full text-error" role="alert">{connection.error}</p>}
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
    </Card>
  );
}

function nodeLabel(name: string) {
  return name === 'DIRECT' ? '直连' : name;
}

const ExitRow = memo(function ExitRow({
  source, group, name, fallback, delay,
}: { source: string | undefined; group: string | undefined; name: string | undefined; fallback: string; delay: number | null }) {
  const destination = source && group
    ? `/nodes?${new URLSearchParams({ source, group })}`
    : '/nodes';

  return (
    <IosGroupLink
      to={destination}
      className="ios-wrapping-tile"
      label={group ? `已选节点 · ${group}` : '当前节点'}
      detail={name ? nodeLabel(name) : fallback}
      trailing={name ? <LatencyBadge delay={delay} /> : undefined}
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
                <span className="ios-detail max-w-[34%] text-right">{row.node ? nodeLabel(row.node.name) : '出口未知'}</span>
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
  const node = knownExit(snapshot);
  const session = snapshot?.cursor.sessionId ?? null;
  const enabled = feed.kind === 'live';
  const nodeScope = session && node ? JSON.stringify([session, config?.runningRevision, node]) : null;
  const profileScope = session ? JSON.stringify([session, config?.savedRevision]) : null;
  const runtime = useAppRead(client, runtimeRequest, nodeScope, { enabled, interval: 15_000 });
  const profiles = useAppRead(client, profileListRequest, profileScope, { enabled, refresh: profileReads });
  const recent = useAppRead(client, recentRequest, session, { enabled, interval: 15_000 });
  const detail = runtime.kind === 'success' && runtime.reply.kind === 'runtime' ? runtime.reply.detail : null;
  const delay = node && detail && detail.state.config.runningRevision === config?.runningRevision
    ? detail.groups.find(({ group }) => group.sourceId === node.group.sourceId && group.name === node.group.name)
      ?.nodes.find((sample) => sample.node.name === node.name)?.delayMs ?? null
    : null;
  const list = profiles.kind === 'success' && profiles.reply.kind === 'profiles' && profiles.reply.reply.kind === 'list'
    ? profiles.reply.reply.list : null;
  const primary = list?.profiles.find((profile) => profile.id === config?.primaryProfile);
  const profileLabel = primary?.label ?? (config?.primaryProfile
    ? (profiles.kind === 'loading' ? '正在读取订阅' : '当前订阅')
    : '切换订阅');
  const applyIssues = config?.latestApply?.issues.length;
  const appliedRevision = config?.runningRevision ?? config?.latestApply?.savedRevision;
  const hasPendingDraft = !!config?.savedRevision && (appliedRevision
    ? config.savedRevision !== appliedRevision
    : !!list?.enabledIds.length);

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
            <Activity className="size-5" aria-hidden="true" />
          </Link>
        </Button>
      </>}>FlClash</PageTitle>
      <div className="ios-stack">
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
            <ConnectionCard snapshot={snapshot} connection={connection} enabled={enabled} />
            <Button variant="outline" className="subscription-capsule justify-self-start"
              aria-label={primary ? `当前订阅，${profileLabel}` : profileLabel}
              aria-haspopup="dialog" aria-expanded={pickerOpen} onClick={() => setPickerOpen(true)}>
              <StatusDot tone={config?.primaryProfile && enabled && core?.status === 'ready' ? 'success' : 'neutral'} />
              <span className="min-w-0 truncate" title={profileLabel}>{profileLabel}</span>
              <ChevronDown className="size-4 shrink-0" aria-hidden="true" />
            </Button>
            {(!!applyIssues || hasPendingDraft) && (
              <Card className="flex flex-wrap items-center justify-between gap-2 px-4 py-2">
                <div className="py-1">
                  <p className="font-semibold">
                    {applyIssues ? config?.runningRevision ? '当前沿用上次成功' : '配置未能生效' : '配置已保存，待应用'}
                  </p>
                  {!!applyIssues && config?.runningRevision && snapshot.state.core.status === 'ready' && (
                    <p className="ios-detail">当前连接仍在运行</p>
                  )}
                </div>
                {!!applyIssues && <Button asChild variant="plain"><Link to="/home/connection">查看错误</Link></Button>}
              </Card>
            )}
            {layout.map((card) => {
              if (card === 'traffic') return <TrafficCard
                key={`traffic:${session}:${config?.runningRevision}`}
                traffic={snapshot.state.core.status === 'ready' ? snapshot.state.core.traffic : null}
                samples={samples}
              />;
              if (card === 'recent') return <RecentRecords key={card} result={recent} />;
              return <IosGroupedSection key={card} title="快捷控制">
                <ModeTile client={client} mode={snapshot.state.core.mode} enabled={enabled && core?.status === 'ready'} />
                <TunTile
                  key={snapshot.cursor.sessionId}
                  client={client}
                  session={snapshot.cursor.sessionId}
                  enabled={enabled}
                  supported={snapshot.capabilities.tun}
                  status={snapshot.state.takeover.tun}
                  reconnect={reconnect}
                  onReconnect={onTunReconnect}
                />
                <ExitRow
                  source={node?.group.sourceId}
                  group={node?.group.name}
                  name={node?.name}
                  fallback={core?.status === 'ready' ? unscopedExit[core.mode] : '暂无运行节点'}
                  delay={delay}
                />
              </IosGroupedSection>;
            })}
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
