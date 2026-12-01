import { ChevronRight } from 'lucide-react';
import { memo, useMemo, useRef, useState, type FormEvent } from 'react';
import { Link, useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ReadRequest, RecordAction, RecordFeed, RecordRow, SessionId } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupTile } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { byteLabel } from '../home/TrafficCard';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';

const feeds = { recent: '最近', active: '活跃', dns: 'DNS', logs: '日志' } satisfies Record<RecordFeed, string>;
const levels = { debug: '调试', info: '信息', warning: '警告', error: '错误' };
const settingsBack = { to: '/settings', label: '设置' };

function rowLabel(row: RecordRow) {
  switch (row.kind) {
    case 'connection': return row.destination;
    case 'dns': return row.domain;
    case 'log': return row.redactedMessage;
  }
}

function rowDetail(row: RecordRow) {
  switch (row.kind) {
    case 'connection': return row.node?.name ?? '出口未知';
    case 'dns': return row.answers.join('、') || '—';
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
        : receipt.kind === 'dnsCleared' ? '已清空 DNS 记录' : '已关闭连接';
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

function RecordsFeed({ client, session, enabled, feed }: Props & { feed: RecordFeed }) {
  const [search, setSearch] = useState('');
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const [refresh, setRefresh] = useState(0);
  const [paused, setPaused] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const cursor = cursors.at(-1) ?? null;
  const request = useMemo(() => ({
    kind: 'records',
    query: { kind: 'page', query: {
      feed, sort: 'newest', cursor, limit: 40, filters: search ? { search } : {},
    } },
  }) satisfies ReadRequest, [cursor, feed, search]);
  const scope = session && JSON.stringify([session, feed, cursor, search]);
  const read = useAppRead(client, request, scope, {
    enabled: enabled && !paused, refresh, ...(!cursor ? { interval: 8_000 } : {}),
  });
  const page = read.kind === 'success' && read.reply.kind === 'records' && read.reply.reply.kind === 'page'
    ? read.reply.reply.page : null;
  const write = useRecordWrite(client, enabled, () => {
    if (feed === 'dns') setCursors([null]);
    setRefresh((value) => value + 1);
  });

  function filter(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setSearch(String(new FormData(event.currentTarget).get('search') ?? '').trim());
    setCursors([null]);
    setPaused(false);
  }

  return (
    <div className="ios-stack">
      <form className="flex min-w-0 flex-wrap items-center gap-2" onSubmit={filter}>
        <input aria-label="搜索记录" className="ios-field min-w-0 flex-1 basis-32" name="search" type="search" placeholder="搜索记录" />
        <Button type="submit" variant="outline">搜索</Button>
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
      <IosGroupedSection title={`${feeds[feed]}记录`}>
        {!page?.rows.length ? (
          <p className="ios-tile text-muted" role="status">
            {read.kind === 'loading' ? '正在读取记录'
              : !page || page.completeness === 'unavailable' ? '记录暂不可用' : '暂无记录'}
          </p>
        ) : page.rows.map((row) => (
          <Link className="ios-tile ios-interactive" to={`/records/${encodeURIComponent(row.id)}?feed=${feed}`} key={row.id}>
            <span className="ios-tile-label">
              <span className="block font-medium">{rowLabel(row)}</span>
              <span className="ios-detail block tabular-nums">{rowDetail(row)} · {dateLabel(row.observedAt)}</span>
            </span>
            <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
          </Link>
        ))}
        {page?.completeness === 'partial' && <p className="ios-tile ios-detail">仅显示已采集的记录</p>}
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
      <PageTitle back={settingsBack}>记录</PageTitle>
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
  const feed = parseFeed(params.get('feed'));
  const [refresh, setRefresh] = useState(0);
  const request = useMemo(() => ({ kind: 'records', query: { kind: 'detail', id } }) satisfies ReadRequest, [id]);
  const scope = session && JSON.stringify([session, id]);
  const result = useAppRead(client, request, scope, { enabled, refresh });
  const detail = result.kind === 'success' && result.reply.kind === 'records' && result.reply.reply.kind === 'detail'
    ? result.reply.reply : null;
  const row = detail?.row;
  const network = detail?.network;
  const write = useRecordWrite(client, enabled, () => setRefresh((value) => value + 1));
  return (
    <>
      <PageTitle back={{ to: feed === 'recent' ? '/records' : `/records?feed=${feed}`, label: '记录' }}>记录详情</PageTitle>
      {row ? (
        <IosGroupedSection>
          <IosGroupTile label={rowLabel(row)} detail={rowDetail(row)} />
          <IosGroupTile label="记录时间" trailing={<span className="tabular-nums wrap-anywhere">{dateLabel(row.observedAt)}</span>} />
          {row.kind === 'connection' && <>
            {network && <IosGroupTile label="传输协议" trailing={<span>{network.toUpperCase()}</span>} />}
            <IosGroupTile label="上传" trailing={<span className="tabular-nums">{byteLabel(row.uploaded)}</span>} />
            <IosGroupTile label="下载" trailing={<span className="tabular-nums">{byteLabel(row.downloaded)}</span>} />
            {row.active && <Button className="m-2" variant="outline" disabled={!enabled || write.pending}
              onClick={() => void write.run({ kind: 'close', id })}>关闭连接</Button>}
          </>}
        </IosGroupedSection>
      ) : <Card className="p-4 text-muted" role="status">{result.kind === 'loading' ? '正在读取记录' : '记录暂不可用'}</Card>}
      {write.notice && (
        <p className={write.notice.error ? 'mt-3 text-error' : 'mt-3 text-muted'} role={write.notice.error ? 'alert' : 'status'}>
          {write.notice.message}
        </p>
      )}
    </>
  );
});
