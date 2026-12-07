import { ChevronRight, ListFilter, RefreshCw } from 'lucide-react';
import { memo, useMemo, useRef, useState, type FormEvent } from 'react';
import { Link, useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ConnectionDns, ConnectionNetwork, ConnectionOutcome, ReadRequest, RecordAction, RecordFeed, RecordRow, RecordsFilters, SessionId } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupTile } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { byteLabel } from '../shell/byte-label';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
import { outboundLabel } from './connection-outbound';

const feeds = { recent: '最近', active: '活跃', dns: 'DNS', logs: '日志' } satisfies Record<RecordFeed, string>;
const feedTitles = { recent: '请求记录', active: '活动连接', dns: 'DNS 查询', logs: '日志' } satisfies Record<RecordFeed, string>;
const levels = { debug: '调试', info: '信息', warning: '警告', error: '错误' };
const settingsBack = { to: '/settings', label: '设置' };
const connectionOutcomes = {
  routing: '正在匹配规则',
  dialing: '正在建立连接',
  connected: '已建立连接',
  rejected: '策略已拒绝',
  routeFailed: '路由失败',
  dialFailed: '拨号失败',
  relayFailed: '转发失败',
  cancelled: '连接已取消',
} satisfies Record<ConnectionOutcome, string>;

function connectionDnsLabel(dns: ConnectionDns | null | undefined) {
  switch (dns?.status) {
    case 'resolved': return dns.answers.join('、');
    case 'noAnswer': return '无地址记录';
    case 'failed': return '解析失败';
    default: return '未知';
  }
}

function rowLabel(row: RecordRow) {
  switch (row.kind) {
    case 'connection': return row.destination;
    case 'dns': return row.domain;
    case 'log': return row.redactedMessage;
  }
}

function rowDetail(row: RecordRow) {
  switch (row.kind) {
    case 'connection': return outboundLabel(row);
    case 'dns': return row.answers.join('、') || '无地址记录';
    case 'log': return levels[row.level];
  }
}

function dateLabel(value: string) {
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? new Date(parsed).toLocaleString() : '—';
}

type Props = { client: AppClient; session: SessionId | null; enabled: boolean };

function useRecordWrite(client: AppClient, enabled: boolean, onDone?: () => void) {
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<{ message: string; error?: boolean }>();

  async function run(action: RecordAction) {
    if (!enabled || busy.current) return false;
    busy.current = true;
    setPending(true);
    setNotice(undefined);
    try {
      const result = await client.write({ requestId: newRequestId(), action: { kind: 'records', action } });
      if (result.kind !== 'records') return false;
      const receipt = result.reply;
      if (receipt.kind === 'logExportCancelled') return true;
      const message = receipt.kind === 'exportLogs' ? `已导出 ${receipt.rows} 条日志`
        : receipt.kind === 'dnsCleared' ? '已清空 DNS 缓存' : '已关闭连接';
      setNotice({ message });
      onDone?.();
      return true;
    } catch (reason) {
      setNotice({ message: errorMessage(reason), error: true });
      return false;
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return { pending, notice, run };
}

function localDateTime(timestamp: number) {
  const offset = new Date(timestamp).getTimezoneOffset() * 60_000;
  return new Date(timestamp - offset).toISOString().slice(0, 16);
}

function ExportSheet({
  operation, onClose,
}: { operation: ReturnType<typeof useRecordWrite>; onClose: () => void }) {
  const [invalid, setInvalid] = useState(false);
  const [defaults] = useState(() => {
    const until = (Math.floor(Date.now() / 60_000) + 1) * 60_000;
    return { from: localDateTime(until - 86_400_000), until: localDateTime(until) };
  });
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const from = new Date(String(fields.get('from') ?? ''));
    const until = new Date(String(fields.get('until') ?? ''));
    if (!Number.isFinite(+from) || !Number.isFinite(+until) || +from >= +until) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    if (await operation.run({ kind: 'exportLogs', range: { from: from.toISOString(), until: until.toISOString() } })) {
      onClose();
    }
  }

  return (
    <IosSheet title="导出日志" onClose={onClose}>
      <form className="space-y-3" onSubmit={(event) => void submit(event)}>
        <label className="block space-y-1"><span className="ios-detail">起始时间</span>
          <input className="ios-field" name="from" type="datetime-local" defaultValue={defaults.from} required />
        </label>
        <label className="block space-y-1"><span className="ios-detail">结束时间</span>
          <input className="ios-field" name="until" type="datetime-local" defaultValue={defaults.until} required />
        </label>
        {invalid && <p className="text-error" role="alert">结束时间必须晚于起始时间</p>}
        {operation.notice?.error && <p className="text-error" role="alert">{operation.notice.message}</p>}
        <Button type="submit" disabled={operation.pending}>{operation.pending ? '正在导出' : '导出'}</Button>
      </form>
    </IosSheet>
  );
}

function ConnectionFiltersSheet({
  filters, ruleOptions, onApply, onClose,
}: {
  filters: RecordsFilters;
  ruleOptions: readonly string[] | null;
  onApply: (filters: RecordsFilters) => void;
  onClose: () => void;
}) {
  const [rules, setRules] = useState(filters.rules ?? []);
  const [ruleSearch, setRuleSearch] = useState('');
  const selected = new Set(rules);
  const ruleQuery = ruleSearch.trim().toLocaleLowerCase();
  const unselected = ruleOptions?.filter((rule) => !selected.has(rule)
    && rule.toLocaleLowerCase().includes(ruleQuery)) ?? [];
  const displayedRules = [...rules, ...unselected.slice(0, 40)];

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const values = new FormData(event.currentTarget);
    const applicationId = String(values.get('applicationId') ?? '').trim();
    const outbound = String(values.get('outbound') ?? '').trim();
    const network = parseNetwork(values.get('network'));
    onApply({
      ...(applicationId && { applicationId }), ...(outbound && { outbound }),
      ...(network && { network }), ...(rules.length && { rules }),
    });
  }

  return (
    <IosSheet title="筛选连接" onClose={onClose}>
      <form className="ios-stack" onSubmit={submit}>
        <label className="block space-y-1"><span className="ios-detail">应用路径</span>
          <input className="ios-field" name="applicationId" defaultValue={filters.applicationId ?? ''} />
        </label>
        <label className="block space-y-1"><span className="ios-detail">实际出口</span>
          <input className="ios-field" name="outbound" defaultValue={filters.outbound ?? ''} placeholder="节点名、DIRECT 或 REJECT" />
        </label>
        <label className="block space-y-1"><span className="ios-detail">传输协议</span>
          <select className="ios-field" name="network" defaultValue={filters.network ?? ''}>
            <option value="">全部</option>
            <option value="tcp">TCP</option>
            <option value="udp">UDP</option>
          </select>
        </label>
        <fieldset className="min-w-0 space-y-2">
          <legend className="ios-detail">匹配规则</legend>
          {(ruleOptions?.length ?? 0) > 1 && (
            <input className="ios-field" type="search" aria-label="搜索规则" placeholder="搜索规则"
              value={ruleSearch} onChange={(event) => setRuleSearch(event.currentTarget.value)} />
          )}
          {displayedRules.length ? (
            <div className="max-h-36 space-y-1 overflow-y-auto">
              {displayedRules.map((rule) => (
                <label className="flex items-start gap-3 px-1 py-2 text-sm" key={rule}>
                  <input className="mt-1 shrink-0" type="checkbox" checked={selected.has(rule)}
                    onChange={(event) => setRules(event.currentTarget.checked
                      ? [...rules, rule] : rules.filter((selected) => selected !== rule))} />
                  <span className="min-w-0 wrap-anywhere">{rule}</span>
                </label>
              ))}
            </div>
          ) : <p className="ios-detail">{ruleOptions === null ? '正在读取规则' : '暂无匹配规则'}</p>}
          {unselected.length > 40 && <p className="ios-detail">搜索可查找其余规则</p>}
        </fieldset>
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" onClick={() => onApply({})}>清空筛选</Button>
          <Button type="submit">应用筛选</Button>
        </div>
      </form>
    </IosSheet>
  );
}

function parseNetwork(value: FormDataEntryValue | null): ConnectionNetwork | undefined {
  return value === 'tcp' || value === 'udp' ? value : undefined;
}

function RecordsFeed({ client, session, enabled, feed }: Props & { feed: RecordFeed }) {
  const [params, setParams] = useSearchParams();
  const connectionFeed = feed === 'recent' || feed === 'active';
  const search = params.get('search') ?? '';
  const applicationId = connectionFeed ? params.get('applicationId') : null;
  const outbound = connectionFeed ? params.get('outbound') : null;
  const network = connectionFeed ? parseNetwork(params.get('network')) : undefined;
  const rules = useMemo(() => connectionFeed ? [...new Set(params.getAll('rule').filter(Boolean))] : [], [connectionFeed, params]);
  const filters = useMemo<RecordsFilters>(() => ({
    ...(search && { search }), ...(applicationId && { applicationId }),
    ...(outbound && { outbound }), ...(network && { network }), ...(rules.length && { rules }),
  }), [applicationId, network, outbound, rules, search]);
  const filterActive = !!(applicationId || outbound || network || rules.length);
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const [refresh, setRefresh] = useState(0);
  const [paused, setPaused] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const cursor = cursors.at(-1) ?? null;
  const request = useMemo(() => ({
    kind: 'records',
    query: { kind: 'page', query: {
      feed, sort: 'newest', cursor, limit: 40, filters, ...(filtersOpen && { includeRuleOptions: true }),
    } },
  }) satisfies ReadRequest, [cursor, feed, filters, filtersOpen]);
  const scope = session && JSON.stringify([session, feed, cursor, filters]);
  const read = useAppRead(client, request, scope, {
    enabled: enabled && !paused, refresh, ...(!cursor ? { interval: 8_000 } : {}),
  });
  const page = read.kind === 'success' && read.reply.kind === 'records' && read.reply.reply.kind === 'page'
    ? read.reply.reply.page : null;
  const write = useRecordWrite(client, enabled, () => {
    if (feed === 'dns') setCursors([null]);
    setRefresh((value) => value + 1);
  });

  function updateFilters(next: RecordsFilters) {
    const updated = new URLSearchParams(params);
    for (const name of ['search', 'applicationId', 'outbound', 'network'] as const) {
      const value = next[name];
      if (value) updated.set(name, value);
      else updated.delete(name);
    }
    updated.delete('rule');
    for (const rule of next.rules ?? []) updated.append('rule', rule);
    setParams(updated, { replace: true });
    setCursors([null]);
    setPaused(false);
  }

  function filter(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    updateFilters({ ...filters, search: String(new FormData(event.currentTarget).get('search') ?? '').trim() });
  }

  return (
    <div className="ios-stack">
      <form className="flex min-w-0 flex-wrap items-center gap-2" onSubmit={filter}>
        <input aria-label="搜索记录" className="ios-field min-w-0 flex-1 basis-32" name="search" type="search"
          defaultValue={search} placeholder={connectionFeed ? '搜索域名、应用或出口' : '搜索记录'} />
        <Button type="submit" variant="outline">搜索</Button>
        {connectionFeed && <Button variant="icon" aria-label="筛选连接" aria-haspopup="dialog" aria-pressed={filterActive}
          onClick={() => setFiltersOpen(true)}><ListFilter className="size-4" aria-hidden="true" /></Button>}
        <Button variant="icon" aria-label="刷新记录" disabled={!enabled} onClick={() => {
          setPaused(false);
          setCursors([null]);
          setRefresh((value) => value + 1);
        }}><RefreshCw className="size-4" aria-hidden="true" /></Button>
      </form>
      {feed !== 'recent' && (
        <div className="flex flex-wrap gap-1">
          {feed === 'active' && <Button variant="plain" disabled={!enabled || write.pending || !page?.rows.length}
            onClick={() => void write.run({ kind: 'closeAll' })}>关闭全部连接</Button>}
          {feed === 'dns' && <Button variant="plain" disabled={!enabled || write.pending}
            onClick={() => void write.run({ kind: 'clearDns' })}>清空 DNS</Button>}
          {feed === 'logs' && <>
            <Button variant="plain" aria-pressed={paused} disabled={!page} onClick={() => setPaused(!paused)}>
              {paused ? '继续刷新' : '暂停刷新'}
            </Button>
            <Button variant="plain" aria-haspopup="dialog" disabled={!enabled || write.pending} onClick={() => setExportOpen(true)}>
              导出日志
            </Button>
          </>}
        </div>
      )}
      {write.notice && !exportOpen && (
        <p className={write.notice.error ? 'text-error' : 'text-muted'} role={write.notice.error ? 'alert' : 'status'}>
          {write.notice.message}
        </p>
      )}
      <IosGroupedSection className="record-list" title={feedTitles[feed]}>
        {!page?.rows.length ? (
          <p className="ios-tile text-muted" role="status">
            {read.kind === 'loading' ? '正在读取记录'
              : !page || page.completeness === 'unavailable' ? '记录暂不可用' : '暂无记录'}
          </p>
        ) : page.rows.map((row) => (
          <Link className="ios-tile ios-interactive"
            to={{ pathname: `/records/${encodeURIComponent(row.id)}`, search: params.toString() }} key={row.id}>
            <span className="ios-tile-label">
              <span className="block font-medium">{rowLabel(row)}</span>
              <span className="ios-detail block tabular-nums">{row.kind !== 'connection' && `${rowDetail(row)} · `}{dateLabel(row.observedAt)}</span>
            </span>
            {row.kind === 'connection' && <strong className="max-w-[35%] text-right text-sm text-accent wrap-anywhere">{outboundLabel(row)}</strong>}
            <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
          </Link>
        ))}
        {page?.completeness === 'partial' && <p className="ios-tile ios-detail">
          {feed === 'dns' ? '显示采集时的 Core 缓存' : '仅显示已采集的记录'}
        </p>}
      </IosGroupedSection>
      {(cursors.length > 1 || page?.cursor) && <div className="flex flex-wrap gap-2">
        {cursors.length > 1 && <Button variant="outline" onClick={() => { setPaused(false); setCursors(cursors.slice(0, -1)); }}>
          上一页
        </Button>}
        {page?.cursor && <Button variant="outline" onClick={() => {
          setPaused(false);
          setCursors([...cursors, page.cursor]);
        }}>下一页</Button>}
      </div>}
      {exportOpen && <ExportSheet operation={write} onClose={() => setExportOpen(false)} />}
      {filtersOpen && <ConnectionFiltersSheet filters={filters}
        ruleOptions={page?.ruleOptions ?? (read.kind === 'error' || !enabled ? [] : null)}
        onClose={() => setFiltersOpen(false)} onApply={(next) => {
        updateFilters({ ...next, ...(search && { search }) });
        setFiltersOpen(false);
      }} />}
    </div>
  );
}

function parseFeed(value: string | null): RecordFeed {
  return value === 'active' || value === 'dns' || value === 'logs' ? value : 'recent';
}

export const RecordsPage = memo(function RecordsPage(props: Props) {
  const [params, setParams] = useSearchParams();
  const feed = parseFeed(params.get('feed'));
  return (
    <>
      <PageTitle back={settingsBack}>连接记录</PageTitle>
      <div className="ios-segments mb-4" role="group" aria-label="记录类型">
        {Object.entries(feeds).map(([value, label]) => (
          <Button
            variant="plain" className="ios-segment" aria-pressed={feed === value} key={value}
            onClick={() => setParams({ feed: value })}
          >{label}</Button>
        ))}
      </div>
      <RecordsFeed key={feed} {...props} feed={feed} />
    </>
  );
});

export const RecordDetails = memo(function RecordDetails({ client, session, enabled, id }: Props & { id: string }) {
  const [params] = useSearchParams();
  const [refresh, setRefresh] = useState(0);
  const request = useMemo(() => ({ kind: 'records', query: { kind: 'detail', id } }) satisfies ReadRequest, [id]);
  const scope = session && JSON.stringify([session, id]);
  const result = useAppRead(client, request, scope, { enabled, refresh });
  const detail = result.kind === 'success' && result.reply.kind === 'records' && result.reply.reply.kind === 'detail'
    ? result.reply.reply : null;
  const row = detail?.row;
  const network = detail?.network;
  const backSearch = params.toString();
  const write = useRecordWrite(client, enabled, () => setRefresh((value) => value + 1));
  return (
    <>
      <PageTitle back={{ to: backSearch ? `/records?${backSearch}` : '/records', label: '记录' }}>记录详情</PageTitle>
      {row ? (
        <div className="ios-stack">
          <header className="px-1">
            <h2 className="text-xl font-semibold wrap-anywhere">{rowLabel(row)}</h2>
            <p className="ios-detail tabular-nums"><span>{row.kind === 'dns' ? '采集时间' : '记录时间'}</span> · {dateLabel(row.observedAt)}</p>
          </header>
          {row.kind === 'connection' ? <>
            <IosGroupedSection title="路由">
              <IosGroupTile label="实际出口" detail={row.diagnostic ? row.diagnostic.outbound ?? '未知' : outboundLabel(row)} />
              {row.diagnostic && <IosGroupTile label="命中策略" detail={row.diagnostic.policy ?? '未知'} />}
              {row.chains && row.chains.length > 1 &&
                <IosGroupTile label="路由链" detail={row.chains.map((hop) => hop.name).join(' ← ')} />}
              {(row.rule || row.diagnostic) && <IosGroupTile label="匹配规则"
                detail={row.rule ? [row.rule, row.rulePayload].filter(Boolean).join(' · ') : '未知'} />}
              {row.applicationId && <IosGroupTile label="应用路径" detail={row.applicationId} />}
            </IosGroupedSection>
            {row.diagnostic && <IosGroupedSection title="连接排查">
              <IosGroupTile label="连接结果" detail={connectionOutcomes[row.diagnostic.outcome]} />
              <IosGroupTile label="DNS 解析" detail={connectionDnsLabel(row.diagnostic.dns)} />
            </IosGroupedSection>}
            <IosGroupedSection title="传输">
              {network && <IosGroupTile label="传输协议" trailing={<span>{network.toUpperCase()}</span>} />}
              <IosGroupTile label="上传" trailing={<span className="tabular-nums">{byteLabel(row.uploaded)}</span>} />
              <IosGroupTile label="下载" trailing={<span className="tabular-nums">{byteLabel(row.downloaded)}</span>} />
            </IosGroupedSection>
            {row.active && <Button variant="outline" disabled={!enabled || write.pending}
              onClick={() => void write.run({ kind: 'close', id })}>关闭连接</Button>}
          </> : (
            <IosGroupedSection>
              <IosGroupTile label={row.kind === 'dns' ? '应答' : '日志级别'} detail={rowDetail(row)} />
              {row.kind === 'dns' && <>
                {row.upstream && <IosGroupTile label="DNS 上游" detail={row.upstream} />}
                {row.ttlSeconds != null && <IosGroupTile label="采集时剩余 TTL"
                  trailing={<span className="tabular-nums">{row.ttlSeconds} 秒</span>} />}
              </>}
            </IosGroupedSection>
          )}
        </div>
      ) : <Card className="p-4 text-muted" role="status">{result.kind === 'loading' ? '正在读取记录' : '记录暂不可用'}</Card>}
      {write.notice && (
        <p className={write.notice.error ? 'mt-3 text-error' : 'mt-3 text-muted'} role={write.notice.error ? 'alert' : 'status'}>
          {write.notice.message}
        </p>
      )}
    </>
  );
});
