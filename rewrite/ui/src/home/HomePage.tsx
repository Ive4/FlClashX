import { ChevronRight, Globe, Plus } from 'lucide-react';
import { useMemo } from 'react';
import { Link } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { AppSnapshot, NodeRef, ReadRequest } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { cn } from '../components/ui/classes';
import { Switch } from '../components/ui/switch';
import { PageTitle } from '../shell/AppShell';
import type { RuntimeFeed } from '../shell/runtime-feed';
import { useAppRead } from '../shell/use-app-read';
import { connectionState } from './connection-state';
import { TrafficCard } from './TrafficCard';
import type { ConnectionActions } from './use-connection';

const runtimeRequest = { kind: 'runtime', query: { kind: 'detail' } } satisfies ReadRequest;
const profilesRequest = { kind: 'profiles', query: { kind: 'list' } } satisfies ReadRequest;
const recentRequest = {
  kind: 'records',
  query: { kind: 'page', query: { feed: 'recent', limit: 3, sort: 'newest', filters: {}, cursor: null } },
} satisfies ReadRequest;

const dotColors = {
  neutral: 'bg-switch',
  success: 'bg-success',
  warning: 'bg-warning',
  error: 'bg-error',
};
const unscopedExit = { rule: '规则决定出口', global: '查看代理组', direct: '直连' };

function SummaryLink({ to, label, value, badge }: { to: string; label: string; value: string; badge?: string }) {
  return (
    <Link to={to} className="flex min-h-11 flex-wrap items-center gap-x-3 gap-y-1 rounded-lg px-4 py-2.5 hover:bg-hover focus-visible:-outline-offset-4">
      <span className={cn('min-w-0 flex-1 wrap-anywhere', badge && 'basis-28')}>
        <span className="block font-medium text-muted">{label}</span>
        <strong className="block text-xl leading-snug">{value}</strong>
      </span>
      <span className="ml-auto flex shrink-0 items-center gap-2 text-muted">
        {badge && <span className="font-medium tabular-nums">{badge}</span>}
        <ChevronRight className="size-5" aria-hidden="true" />
      </span>
    </Link>
  );
}

function ConnectionCard({
  snapshot, connection, enabled, node, delay,
}: { snapshot: AppSnapshot; connection: ConnectionActions; enabled: boolean; node: NodeRef | undefined; delay: number | null }) {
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
  const { core } = snapshot.state;
  const exit = core.status === 'ready' ? unscopedExit[core.mode] : '暂无运行节点';

  return (
    <Card>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 px-4 py-3">
        <Link
          to="/home/connection"
          aria-label={`连接详情，${status.title}`}
          className="flex min-h-11 min-w-0 flex-1 basis-32 items-start gap-3 rounded-lg py-0.5 wrap-anywhere"
        >
          <span aria-hidden="true" className={cn('mt-[0.44em] size-3.5 shrink-0 rounded-full', dotColors[status.tone])} />
          <span className="min-w-0" role="status">
            <strong className="block text-[1.375rem] leading-snug">{status.title}</strong>
            <span className="block text-muted">{status.detail}</span>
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
            <Link to="/profiles/import"><Plus className="size-5" aria-hidden="true" />添加订阅</Link>
          </Button>
        )}
      </div>
      {(!configured || stopping || needsStopButton || permission || connection.error) && (
        <div className="mx-4 mb-3 flex flex-wrap items-center gap-2">
          {!configured && <p className="w-full text-muted">导入一份配置即可连接。</p>}
          {requestingStart && <p className="w-full text-muted" role="status">正在请求连接</p>}
          {connection.pending === 'stop' && phase.kind !== 'stopping' && (
            <p className="w-full text-muted" role="status">正在请求停止</p>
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
      {showSwitch && (
        <>
          <div className="mx-4 border-t border-divider" />
          <SummaryLink
            to="/nodes"
            label={node ? `已选节点 · ${node.group.name}` : '节点'}
            value={node ? nodeLabel(node.name) : exit}
            {...(delay === null ? {} : { badge: `${delay} ms` })}
          />
        </>
      )}
    </Card>
  );
}

function nodeLabel(name: string) {
  return name === 'DIRECT' ? '直连' : name;
}

function RecentRecords({ result }: { result: ReturnType<typeof useAppRead> }) {
  const page = result.kind === 'success' && result.reply.kind === 'records' && result.reply.reply.kind === 'page'
    ? result.reply.reply.page
    : null;
  const rows = page?.rows.filter((row) => row.kind === 'connection').slice(0, 3) ?? [];
  const emptyLabel = result.kind === 'loading' ? '正在读取连接记录'
    : result.kind === 'idle' || result.kind === 'error' || page?.completeness === 'unavailable' ? '连接记录暂不可用'
      : '暂无连接记录';

  return (
    <section aria-labelledby="recent-heading">
      <h2 id="recent-heading" className="mb-2 text-xl font-semibold text-muted">最近连接</h2>
      <Card>
        {rows.length ? (
          <ul className="divide-y divide-divider px-2">
            {rows.map((row) => (
              <li key={row.id}>
                <Link
                  className="flex min-h-12 items-center gap-2.5 rounded-lg px-2 py-2 hover:bg-hover focus-visible:-outline-offset-3"
                  to={`/records/${encodeURIComponent(row.id)}`}
                >
                  <Globe className="size-6 shrink-0 text-muted" aria-hidden="true" />
                  <strong className="min-w-0 flex-1 wrap-anywhere">{row.destination}</strong>
                  <span className="max-w-[34%] text-right text-muted wrap-anywhere">{row.node ? nodeLabel(row.node.name) : '出口未知'}</span>
                  <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
                </Link>
              </li>
            ))}
          </ul>
        ) : <p className="px-4 py-3 text-muted">{emptyLabel}</p>}
        {page?.completeness === 'partial' && (
          <p className="px-4 pb-3 text-muted">仅显示已采集的记录</p>
        )}
      </Card>
    </section>
  );
}

export function HomePage({
  client, feed, connection, retry,
}: { client: AppClient; feed: RuntimeFeed; connection: ConnectionActions; retry: () => void }) {
  const { snapshot, samples } = feed;
  const config = snapshot?.state.config;
  const core = snapshot?.state.core;
  const [selected] = core?.selectedNodes ?? [];
  const node = core?.status === 'ready' && core.mode !== 'direct' && core.selectedNodes.length === 1
    && selected && config?.primaryProfile === selected.group.sourceId
    && config.activeSourceIds.includes(selected.group.sourceId)
    ? selected
    : undefined;
  const scope = snapshot?.cursor.sessionId ?? null;
  const enabled = feed.kind === 'live';
  const nodeScope = scope && node ? JSON.stringify([scope, config?.runningRevision, node]) : null;
  const profileScope = scope && config?.primaryProfile
    ? JSON.stringify([scope, config.primaryProfile, config.savedRevision])
    : null;
  const runtime = useAppRead(client, runtimeRequest, nodeScope, { enabled });
  const profiles = useAppRead(client, profilesRequest, profileScope, { enabled });
  const recent = useAppRead(client, recentRequest, scope, { enabled, interval: 15_000 });
  const detail = runtime.kind === 'success' && runtime.reply.kind === 'runtime' ? runtime.reply.detail : null;
  const delay = useMemo(() => node && detail && detail.state.config.runningRevision === config?.runningRevision
    ? detail.groups.find(({ group }) => group.sourceId === node.group.sourceId && group.name === node.group.name)
      ?.nodes.find((sample) => sample.node.name === node.name)?.delayMs ?? null
    : null, [node, detail, config?.runningRevision]);
  const primary = useMemo(() => profiles.kind === 'success' && profiles.reply.kind === 'profiles' && profiles.reply.reply.kind === 'list'
    ? profiles.reply.reply.list.profiles.find((profile) => profile.id === config?.primaryProfile)
    : undefined, [profiles, config?.primaryProfile]);
  const profileLabel = primary?.label ?? (profileScope
    ? (profiles.kind === 'loading' ? '正在读取订阅' : '订阅名称暂不可用')
    : '暂无订阅');
  const applyIssues = config?.latestApply?.issues.length;
  const hasPendingDraft = !!config?.savedRevision && config.savedRevision !== config.runningRevision
    && (config.runningRevision !== null || config.latestApply?.effect === 'draftOnly');

  return (
    <>
      <PageTitle brand>FlClashX</PageTitle>
      <div className="space-y-4">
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
            <ConnectionCard snapshot={snapshot} connection={connection} enabled={enabled} node={node} delay={delay} />
            {(!!applyIssues || hasPendingDraft) && (
              <Card className="flex flex-wrap items-center justify-between gap-2 px-4 py-2">
                <div className="py-1">
                  <p className="font-semibold">
                    {applyIssues ? config?.runningRevision ? '当前沿用上次成功' : '配置未能生效' : '配置已保存，待应用'}
                  </p>
                  {!!applyIssues && config?.runningRevision && snapshot.state.core.status === 'ready' && (
                    <p className="text-muted">当前连接仍在运行</p>
                  )}
                </div>
                {!!applyIssues && <Button asChild variant="outline"><Link to="/home/connection">查看错误</Link></Button>}
              </Card>
            )}
            <TrafficCard traffic={snapshot.state.core.status === 'ready' ? snapshot.state.core.traffic : null} samples={samples} />
            <Card><SummaryLink to="/profiles" label="当前订阅" value={profileLabel} /></Card>
            <RecentRecords result={recent} />
          </>
        )}
      </div>
    </>
  );
}
