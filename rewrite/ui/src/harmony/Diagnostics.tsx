import { Activity, FileDown, ListFilter, Pause, Play, RadioTower, RefreshCw, Trash2 } from 'lucide-react';
import { useState } from 'react';
import { Link, useParams, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection, StatusDot } from './components/ios-grouped';
import { PageTitle } from './AppShell';
import { requests, type RequestRow } from './sample-data';
import { ActionRow, ConfirmSheet, FormSheet, IconAction, SearchBox, choice, field, homeBack, settingsBack, textValue, type Back, type FieldGroup } from './view';

type Feed = 'recent' | 'active' | 'dns' | 'logs';
type DnsRow = { id: string; domain: string; type: string; answer: string; transport: string; server: string; time: string };
type LogRow = { id: string; level: 'INFO' | 'WARN' | 'ERROR'; message: string; time: string };

const titles: Record<Feed, string> = { recent: '请求记录', active: '活动连接', dns: 'DNS 查询', logs: '日志' };

const dns: DnsRow[] = [
  { id: 'tg', domain: 'api.telegram.example', type: 'A', answer: '203.0.113.14', transport: 'HTTPS', server: 'dns.example', time: '14:26:07' },
  { id: 'wx', domain: 'work.weixin.example', type: 'AAAA', answer: '2001:db8::24', transport: 'UDP', server: '192.0.2.53', time: '14:25:41' },
  { id: 'sa', domain: 'updates.example', type: 'A', answer: '198.51.100.8', transport: 'HTTPS', server: 'dns.example', time: '14:25:10' },
  { id: 'no', domain: 'workspace.notes.example', type: 'A', answer: '203.0.113.31', transport: 'TCP', server: '192.0.2.53', time: '14:24:38' },
  { id: 'fx', domain: 'support.example', type: 'A', answer: '192.0.2.16', transport: 'UDP', server: '192.0.2.53', time: '14:24:14' },
];

const logs: LogRow[] = [
  { id: 'run', level: 'INFO', message: '核心已启动，载入 2 份示例配置', time: '14:23:42' },
  { id: 'resolve', level: 'INFO', message: 'DNS 查询使用 HTTPS 传输', time: '14:23:44' },
  { id: 'group', level: 'WARN', message: '工作网络的备用节点延迟偏高', time: '14:25:04' },
  { id: 'failure', level: 'ERROR', message: '示例提供者更新超时，继续使用上次配置', time: '14:25:13' },
  { id: 'route', level: 'INFO', message: '工作网络 · 通讯组选择办公网络 01', time: '14:26:08' },
];

function isFeed(value: string | undefined): value is Feed {
  return value === 'recent' || value === 'active' || value === 'dns' || value === 'logs';
}

function rootBack(from: string | null): Back {
  switch (from) {
    case 'home': return homeBack;
    case 'rules': return { to: '/settings/application-rules', label: '应用与分流' };
    case 'connection': return { to: '/home/connection', label: '连接详情' };
    case 'dns': return { to: '/settings/dns', label: 'DNS 覆写' };
    default: return settingsBack;
  }
}

function detailLink(feed: Feed, id: string, params: URLSearchParams) {
  const query = params.toString();
  return `/settings/records/${feed}/${id}${query ? `?${query}` : ''}`;
}

function filters(feed: Feed): FieldGroup[] {
  const sort = choice('sort', '排序', ['最近优先', '最早优先']);
  if (feed === 'dns') return [{ title: 'DNS 记录', fields: [choice('transport', '传输', ['全部', 'HTTPS', 'UDP', 'TCP']), sort] }];
  if (feed === 'logs') return [{ title: '日志条件', fields: [choice('level', '级别', ['全部', 'INFO', 'WARN', 'ERROR']), sort] }];
  return [{ title: '请求条件', fields: [
    choice('source', '配置', ['全部', '日常网络', '工作网络']),
    choice('protocol', '协议', ['全部', 'TCP', 'QUIC']),
    choice('app', '应用', ['全部', 'Safari', '企业微信', 'Telegram', 'Notion', 'Firefox', '邮件']),
    choice('status', '连接状态', ['全部', '活跃', '已结束']),
    sort,
  ] }];
}

function RequestDetails({ record, active, onClose }: { record: RequestRow; active: boolean; onClose: () => void }) {
  return (
    <>
      <IosGroupedSection title="请求">
        <IosGroupTile icon={Activity} label="目标地址" detail={record.host} />
        <IosGroupTile label="应用" detail={record.app} />
        <IosGroupTile label="连接时间" detail={record.time} />
        <IosGroupTile label="协议" detail={record.protocol} />
        <IosGroupTile label="状态" trailing={<StatusDot tone={active ? 'success' : 'neutral'} />}
          detail={active ? '活跃' : '已结束'} />
      </IosGroupedSection>
      <IosGroupedSection title="路由">
        <IosGroupTile label="命中规则" detail={record.rule} />
        <IosGroupTile label="所属策略组" detail={record.group} />
        <IosGroupTile label="实际出口" detail={record.exit} />
        <IosGroupTile label="配置来源" detail={record.source} />
      </IosGroupedSection>
      <IosGroupedSection title="流量">
        <IosGroupTile label="上传" trailing={<span className="ios-detail tabular-nums">{record.upload}</span>} />
        <IosGroupTile label="下载" trailing={<span className="ios-detail tabular-nums">{record.download}</span>} />
      </IosGroupedSection>
      {active && <Button type="button" variant="outline" className="text-error" onClick={onClose}>关闭连接</Button>}
    </>
  );
}

export function Diagnostics({ connected, logging }: { connected: boolean; logging: boolean }) {
  const { feed: current, id } = useParams();
  const [params, setParams] = useSearchParams();
  const [panel, setPanel] = useState<'filters' | 'export' | 'clear' | 'close-one' | null>(null);
  const [closed, setClosed] = useState<string[]>([]);
  const [paused, setPaused] = useState(false);
  const [notice, setNotice] = useState<string>();
  const feed = isFeed(current) ? current : 'recent';
  const back = rootBack(params.get('from'));
  const filtersGroups = filters(feed);
  const query = params.get('q') ?? '';
  const term = query.trim().toLocaleLowerCase();
  const matches = (value: string) => value.toLocaleLowerCase().includes(term);
  const allow = (key: string, value: string) => {
    const filter = params.get(key);
    return !filter || filter === '全部' || filter === value;
  };
  const active = (row: RequestRow) => connected && row.active && !closed.includes(row.id);
  const ownRequests = requests.filter((row) => matches(`${row.host} ${row.app} ${row.exit}`)
    && (feed !== 'active' || active(row)) && allow('source', row.source) && allow('protocol', row.protocol)
    && allow('app', row.app) && allow('status', active(row) ? '活跃' : '已结束'));
  const dnsRows = dns.filter((row) => matches(`${row.domain} ${row.answer}`) && allow('transport', row.transport));
  const logRows = logs.filter((row) => matches(row.message) && allow('level', row.level));
  const order = <T extends { time: string }>(rows: T[]) => [...rows].sort((a, b) =>
    params.get('sort') === '最早优先' ? a.time.localeCompare(b.time) : b.time.localeCompare(a.time));
  const nodes = { recent: ownRequests, active: ownRequests, dns: dnsRows, logs: logRows };
  const count = nodes[feed].length;
  const close = () => setPanel(null);
  const setSearch = (value: string) => {
    const next = new URLSearchParams(params);
    if (value) next.set('q', value);
    else next.delete('q');
    setParams(next, { replace: true });
  };

  if (feed === 'logs' && !logging) return (
    <>
      <PageTitle back={back}>日志</PageTitle>
      <IosGroupedSection>
        <IosGroupTile label="日志已关闭" detail="可在常规设置中开启日志记录。" />
        <IosGroupLink to="/settings/general" label="常规设置" />
      </IosGroupedSection>
    </>
  );

  if (id) {
    const item = requests.find((row) => row.id === id);
    const dnsRow = dns.find((row) => row.id === id);
    const log = logs.find((row) => row.id === id);
    const queryString = params.toString();
    const detailBack = { to: `/settings/records/${feed}${queryString ? `?${queryString}` : ''}`, label: titles[feed] };
    const found = feed === 'dns' ? dnsRow : feed === 'logs' ? log : item;

    return (
      <>
        <PageTitle back={detailBack}>{feed === 'dns' ? 'DNS 详情' : feed === 'logs' ? '日志详情' : '请求详情'}</PageTitle>
        <div className="ios-stack">
          {!found && <IosGroupedSection><IosGroupTile label="找不到这条记录" /></IosGroupedSection>}
          {(feed === 'recent' || feed === 'active') && item && <RequestDetails record={item}
            active={active(item)} onClose={() => setPanel('close-one')} />}
          {feed === 'dns' && dnsRow && <IosGroupedSection title="响应">
            <IosGroupTile label="域名" detail={dnsRow.domain} />
            <IosGroupTile label="查询类型" detail={dnsRow.type} />
            <IosGroupTile label="应答" detail={dnsRow.answer} />
            <IosGroupTile label="传输" detail={dnsRow.transport} />
            <IosGroupTile label="服务器" detail={dnsRow.server} />
            <IosGroupTile label="记录时间" detail={dnsRow.time} />
            <IosGroupLink to={`/settings/records/recent/${dnsRow.id}`} label="查看相关请求" />
          </IosGroupedSection>}
          {feed === 'logs' && log && <IosGroupedSection title="日志条目">
            <IosGroupTile label="级别" detail={log.level} />
            <IosGroupTile label="时间" detail={log.time} />
            <IosGroupTile label="内容" detail={log.message} />
            <ActionRow label="复制内容" onClick={() => setNotice('复制日志后的反馈示例')} />
          </IosGroupedSection>}
          {notice && <p role="status" className="ios-detail">{notice}</p>}
        </div>
        {panel === 'close-one' && item && <ConfirmSheet title="关闭连接" action="关闭连接" danger close={close}
          confirm={() => { setClosed([...closed, item.id]); setNotice('已关闭 · 示例'); close(); }}>
          关闭 {item.host} 的活动连接。请求记录仍可查看。
        </ConfirmSheet>}
      </>
    );
  }

  const clearAction = feed === 'dns' ? '清理 DNS 缓存' : feed === 'active' ? '关闭全部连接' : '清空筛选';

  return (
    <>
      <PageTitle back={back} actions={<>
        <IconAction icon={paused ? Play : Pause} label={paused ? '继续采集' : '暂停采集'} onClick={() => setPaused(!paused)} />
        <IconAction icon={FileDown} label="导出" onClick={() => setPanel('export')} />
      </>}>{titles[feed]}</PageTitle>
      <div className="ios-stack">
        {(feed === 'recent' || feed === 'active') && <IosGroupedSection>
          <IosGroupLink to={`/settings/records/${feed === 'recent' ? 'active' : 'recent'}${params.get('from') ? `?from=${params.get('from')}` : ''}`}
            label={feed === 'recent' ? '活动连接' : '请求记录'} />
        </IosGroupedSection>}
        <div className="ui-search-actions">
          <SearchBox label={feed === 'logs' ? '搜索日志' : feed === 'dns' ? '搜索域名' : '搜索域名或应用'} value={query} change={setSearch} />
          <IconAction icon={ListFilter} label="筛选" onClick={() => setPanel('filters')} />
        </div>
        {paused && <p role="status" className="ios-detail">已暂停 · 示例记录保持在此处</p>}
        {notice && <p role="status" className="ios-detail">{notice}</p>}
        <IosGroupedSection title={`${count} 条记录`}>
          {(feed === 'recent' || feed === 'active') && order(ownRequests).map((row) => (
            <IosGroupLink to={detailLink(feed, row.id, params)} label={row.host} detail={`${row.app} · ${row.exit}`}
              key={row.id} trailing={<time className="ios-detail tabular-nums">{row.time}</time>} />
          ))}
          {feed === 'dns' && order(dnsRows).map((row) => (
            <IosGroupLink to={detailLink(feed, row.id, params)} icon={RadioTower} label={row.domain}
              detail={`${row.type} · ${row.answer}`} key={row.id} trailing={<time className="ios-detail tabular-nums">{row.time}</time>} />
          ))}
          {feed === 'logs' && order(logRows).map((row) => (
            <IosGroupLink to={detailLink(feed, row.id, params)} label={row.message} detail={row.level}
              key={row.id} trailing={<time className="ios-detail tabular-nums">{row.time}</time>} />
          ))}
          {!count && <IosGroupTile label={!connected && feed === 'active' ? '当前未连接' : '没有符合条件的记录'} />}
        </IosGroupedSection>
        <IosGroupedSection>
          <ActionRow icon={RefreshCw} label="刷新" onClick={() => setNotice('已展示最新示例记录')} />
          <ActionRow icon={Trash2} label={clearAction} onClick={() => {
            if (feed === 'dns' || feed === 'active') setPanel('clear');
            else {
              const next = new URLSearchParams();
              const from = params.get('from');
              if (from) next.set('from', from);
              setParams(next);
            }
          }} />
        </IosGroupedSection>
      </div>
      {panel === 'filters' && <FormSheet title="筛选" close={close} action="应用" groups={filtersGroups}
        initial={Object.fromEntries(params)} save={(values) => {
          const next = new URLSearchParams(params);
          for (const group of filtersGroups) for (const spec of group.fields) next.set(spec.id, textValue(values, spec.id, String(spec.initial)));
          setParams(next, { replace: true }); close();
        }} />}
      {panel === 'export' && <FormSheet title={`导出${titles[feed]}`} close={close} action="导出" groups={[{
        title: '导出范围', fields: [choice('range', '时间范围', ['最近 1 小时', '今天', '全部记录']), field('filename', '文件名', `${feed}.json`)],
      }]} save={() => { setNotice('导出完成 · 示例'); close(); }} />}
      {panel === 'clear' && <ConfirmSheet title={clearAction} close={close} action="确认" danger confirm={() => {
        if (feed === 'active') setClosed(requests.filter(active).map(({ id: rowId }) => rowId));
        setNotice(`${clearAction}完成 · 示例`);
        close();
      }}>{feed === 'dns' ? '清理缓存后仍可查看历史 DNS 查询。' : '关闭所有活动连接。已有请求记录会保留。'}</ConfirmSheet>}
    </>
  );
}
