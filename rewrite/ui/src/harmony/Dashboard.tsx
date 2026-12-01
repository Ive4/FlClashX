import { Activity, ArrowDown, ArrowDownUp, ArrowUp, ChevronDown, ChevronRight, CircleDot, CircleHelp, Cpu, Gauge, Globe, Laptop, ListChecks, Network, Pause, Pencil, Play, Plus, Route, ShieldCheck, SlidersHorizontal, Zap } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { Link } from 'react-router';

import { Button } from './components/button';
import { Card } from './components/card';
import { IosGroupLink, IosGroupTile, IosGroupedSection, StatusDot } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { PageTitle } from './AppShell';
import type { AppRule, Profile, UiPlatform } from './sample-data';
import { hasPackages, isDesktop, proxyGroups, requests } from './sample-data';
import { ActionMenu, ActionRow, FormSheet, IconAction, ToggleRow, field, homeBack, textValue } from './view';

export type ModeLabel = '规则' | '全局' | '直连';
export const modeLabels = ['规则', '全局', '直连'] satisfies ModeLabel[];

export type DashboardKey = 'route' | 'traffic' | 'profiles' | 'connections' | 'groups' | 'service' | 'ip' | 'memory' | 'vpn' | 'takeover';
const dashboardSections: Record<DashboardKey, string> = {
  route: '出站', traffic: '网络流量', profiles: '网络概览', connections: '连接统计',
  groups: '代理组', service: '服务状态', ip: '内网 IP', memory: '内存', vpn: 'VPN', takeover: '网络接管',
};
export const baseSections: DashboardKey[] = ['traffic', 'route', 'profiles', 'groups'];
const allSections: DashboardKey[] = [...baseSections, 'connections', 'service', 'ip', 'memory', 'vpn', 'takeover'];

const modeIcons = { 规则: ListChecks, 全局: Globe, 直连: CircleDot };

const curves = {
  upload: [22, 29, 26, 42, 21, 46, 33, 38, 65, 41, 28, 45, 38, 53, 42, 48, 34],
  download: [31, 43, 36, 78, 58, 66, 43, 95, 72, 85, 61, 79, 65, 100, 63, 82, 74],
};

function curvePath(values: number[]) {
  const points = values.map((value, index) => ({ x: 2 + index * 316 / (values.length - 1), y: 70 - 0.65 * value }));
  return points.map((point, index) => {
    const previous = points[index - 1];
    if (!previous) return `M ${point.x} ${point.y}`;
    const middle = (point.x + previous.x) / 2;
    return `C ${middle} ${previous.y} ${middle} ${point.y} ${point.x} ${point.y}`;
  }).join(' ');
}

export function Traffic({ connected }: { connected: boolean }) {
  return (
    <section aria-labelledby="dashboard-traffic">
      <Card className="traffic-card ui-traffic ui-dashboard-card">
        <h2 id="dashboard-traffic" className="ui-dashboard-heading">
          <Gauge aria-hidden="true" />网络流量
        </h2>
        <dl className="traffic-grid">
          <div className="traffic-lane">
            <dt><ArrowUp aria-hidden="true" className="traffic-up size-4" />上传</dt>
            <dd className="traffic-rate tabular-nums">{connected ? '324' : '0'} <span className="traffic-unit">KB/s</span></dd>
          </div>
          <div className="traffic-lane">
            <dt><ArrowDown aria-hidden="true" className="traffic-down size-4" />下载</dt>
            <dd className="traffic-rate tabular-nums">{connected ? '8.24' : '0'} <span className="traffic-unit">MB/s</span></dd>
          </div>
        </dl>
        <svg className="traffic-plot" role="img" aria-label="示例上传和下载曲线" viewBox="0 0 320 72" preserveAspectRatio="none">
          <path d="M 2 32 H 318 M 2 53 H 318" className="ui-graph-lines" vectorEffect="non-scaling-stroke" />
          <path d={connected ? curvePath(curves.download) : 'M 2 68 H 318'} className="traffic-down" />
          <path d={connected ? curvePath(curves.upload) : 'M 2 71 H 318'} className="traffic-up" />
        </svg>
      </Card>
    </section>
  );
}

function DashboardLayout({ items, available, change, close }: {
  items: DashboardKey[]; available: DashboardKey[]; change: (items: DashboardKey[]) => void; close: () => void;
}) {
  const [draft, setDraft] = useState(items);

  function move(index: number, offset: number) {
    const before = draft[index];
    const after = draft[index + offset];
    if (!before || !after) return;
    const next = [...draft];
    next[index] = after;
    next[index + offset] = before;
    setDraft(next);
  }

  return (
    <IosSheet title="编辑仪表盘" onClose={close}>
      <div className="ios-stack">
        <IosGroupedSection title="显示顺序">
          <IosGroupTile label="连接状态" detail="固定在首屏" />
          {draft.map((item, index) => (
            <div key={item} className="ios-tile">
              <span className="ios-tile-label">{dashboardSections[item]}</span>
              <IconAction icon={ArrowUp} label={`上移${dashboardSections[item]}`} disabled={index === 0} onClick={() => move(index, -1)} />
              <IconAction icon={ArrowDown} label={`下移${dashboardSections[item]}`} disabled={index === draft.length - 1} onClick={() => move(index, 1)} />
              <Button variant="plain" type="button" aria-label={`移除${dashboardSections[item]}`}
                onClick={() => setDraft(draft.filter((entry) => entry !== item))}>移除</Button>
            </div>
          ))}
        </IosGroupedSection>
        {available.some((item) => !draft.includes(item)) && (
          <IosGroupedSection title="可添加的组件">
            {available.filter((item) => !draft.includes(item)).map((item) => (
              <ActionRow key={item} icon={Plus} label={dashboardSections[item]} onClick={() => setDraft([...draft, item])} />
            ))}
          </IosGroupedSection>
        )}
        <div className="ui-form-actions">
          <Button variant="plain" type="button" onClick={() => setDraft(baseSections)}>恢复默认</Button>
          <Button type="button" onClick={() => { change(draft); close(); }}>完成</Button>
        </div>
      </div>
    </IosSheet>
  );
}

type Service = { name: string; address: string; latency: string };

function Services() {
  const [services, setServices] = useState<Service[]>([
    { name: '连通性检测', address: 'https://connectivity.example/generate_204', latency: '42 ms' },
    { name: '境外服务', address: 'https://global.example/generate_204', latency: '86 ms' },
  ]);
  const [edit, setEdit] = useState<{ index: number } | null>(null);
  const [notice, setNotice] = useState(false);
  const service = edit ? services[edit.index] : undefined;

  return (
    <>
      <IosGroupedSection title="服务状态">
        {services.map(({ name, address, latency }, index) => (
          <ActionRow key={address} label={name} detail={address} value={latency} onClick={() => setEdit({ index })} />
        ))}
        <ActionRow label="检测全部" icon={Gauge} onClick={() => setNotice(true)} />
        <ActionRow label="添加服务" icon={Plus} onClick={() => setEdit({ index: services.length })} />
      </IosGroupedSection>
      {notice && <p className="ios-detail pt-2" role="status">示例检测完成</p>}
      {edit && <FormSheet title={service ? '编辑服务' : '添加服务'} close={() => setEdit(null)}
        groups={[{ title: '检测目标', fields: [field('name', '名称', service?.name), field('url', '地址', service?.address, 'url')] }]}
        note={service && <Button variant="plain" type="button" className="text-error"
          onClick={() => { setServices(services.filter((_, index) => index !== edit.index)); setEdit(null); }}>移除服务</Button>}
        save={(values) => {
          const next = [...services];
          next[edit.index] = { name: textValue(values, 'name', service?.name ?? '新服务'), address: textValue(values, 'url', service?.address ?? 'https://service.example'), latency: '—' };
          setServices(next);
          setEdit(null);
        }} />}
    </>
  );
}

export type DashboardProps = {
  platform: UiPlatform;
  connected: boolean;
  setConnected: (connected: boolean) => void;
  mode: ModeLabel;
  setMode: (mode: ModeLabel) => void;
  profiles: Profile[];
  applied: string[];
  selected: Readonly<Record<string, string>>;
  rules: AppRule[];
  sections: DashboardKey[];
  setSections: (sections: DashboardKey[]) => void;
};

export function Dashboard({ platform, connected, setConnected, mode, setMode, profiles, applied, selected, rules, sections, setSections }: DashboardProps) {
  const [panel, setPanel] = useState<'layout' | 'profiles' | 'memory' | 'copy-ip' | null>(null);
  const [enabledTakeover, setEnabledTakeover] = useState(false);
  const [vpn, setVpn] = useState(true);
  const primary = profiles.find(({ id }) => id === applied[0]);
  const primaryGroup = proxyGroups.find(({ profile }) => profile === primary?.id);
  const currentNode = primaryGroup?.nodes.find(({ id }) => id === selected[primaryGroup.id]) ?? primaryGroup?.nodes[0];
  const route = !connected ? '暂无运行节点'
    : mode === '规则' ? '按规则分流' : mode === '直连' ? '直连' : currentNode?.name ?? '查看代理组';
  const extras = Math.max(0, applied.length - 1);
  const profileSummary = primary ? `${primary.name}${extras > 0 ? ` +${extras}` : ''}` : '暂无生效配置';
  const ruleSummary = rules.length ? `${rules.length} 条规则` : '跟随默认规则';
  const available = allSections.filter((section) => section !== 'vpn' || hasPackages(platform))
    .filter((section) => section !== 'takeover' || isDesktop(platform));

  const routePath = mode === '规则' && connected ? '/settings/application-rules?from=home'
    : primaryGroup ? `/nodes?group=${primaryGroup.id}&from=home` : '/nodes';

  const content: Record<DashboardKey, ReactNode> = {
    route: <Card className="ui-dashboard-card ui-outbound-card">
      <h2 className="ui-dashboard-heading"><Route aria-hidden="true" />出站</h2>
      <div className="ui-outbound-buttons" role="group" aria-label="出站模式">
        {modeLabels.map((label) => {
          const Icon = modeIcons[label];
          return <Button key={label} type="button" variant="plain" aria-pressed={mode === label}
            onClick={() => setMode(label)}><Icon aria-hidden="true" />{label}</Button>;
        })}
      </div>
    </Card>,
    profiles: <IosGroupedSection className="ui-dashboard-section" title="网络概览">
      <IosGroupLink className="overview-link" to="/profiles?from=home" label="生效配置"
        trailing={<span className="ios-detail overview-value">{profileSummary}</span>} />
      <IosGroupLink className="overview-link" to="/settings/application-rules?from=home" label="应用分流"
        trailing={<span className="ios-detail overview-value">{ruleSummary}</span>} />
    </IosGroupedSection>,
    traffic: <Traffic connected={connected} />,
    connections: <IosGroupedSection className="ui-dashboard-section" title="连接统计">
      <IosGroupLink to="/settings/records/active?from=home" label="活动连接" icon={Network}
        trailing={<span className="ios-detail tabular-nums">{connected ? 3 : 0}</span>} />
      {requests.slice(0, 2).map((item) => (
        <IosGroupLink key={item.id} to={`/settings/records/recent/${item.id}?from=home`}
          label={item.host} detail={item.exit} icon={Globe} />
      ))}
      <IosGroupLink to="/settings/records/recent?from=home" label="查看请求记录" />
    </IosGroupedSection>,
    groups: <IosGroupedSection className="ui-dashboard-section" title="代理组">
      {proxyGroups.filter(({ profile }) => applied.includes(profile)).map(({ id, name, profile }) => (
        <IosGroupLink key={id} to={`/nodes?group=${id}&from=home`} label={name}
          detail={profiles.find((item) => item.id === profile)?.name} />
      ))}
    </IosGroupedSection>,
    service: <Services />,
    ip: <IosGroupedSection title="内网 IP">
      <ActionRow label="无线局域网" icon={Laptop} value="192.0.2.24" onClick={() => setPanel('copy-ip')} />
    </IosGroupedSection>,
    memory: <IosGroupedSection title="内存">
      <IosGroupTile label="FlClash" icon={Cpu} trailing={<span className="ios-detail tabular-nums">92.4 MB</span>} />
      <IosGroupTile label="Core" trailing={<span className="ios-detail tabular-nums">{connected ? '128.2 MB' : '未运行'}</span>} />
      <ActionRow label="释放内存" onClick={() => setPanel('memory')} />
    </IosGroupedSection>,
    vpn: <IosGroupedSection title="VPN">
      <ToggleRow label="VPN 接管" checked={vpn} change={setVpn} />
      <IosGroupLink to="/settings/network?from=home" label="VPN 设置" />
    </IosGroupedSection>,
    takeover: <IosGroupedSection title="网络接管">
      <ToggleRow label="系统代理" checked={enabledTakeover} change={setEnabledTakeover} />
      <IosGroupLink to="/settings/tun?from=home" label="虚拟网卡" />
    </IosGroupedSection>,
  };

  return (
    <>
      <PageTitle plainActions actions={<>
        <IconAction icon={Pencil} label="编辑仪表盘" onClick={() => setPanel('layout')} />
        <Button asChild variant="icon" className="ui-core-status">
          <Link to="/home/connection" aria-label="查看连接诊断"><ShieldCheck className="size-5" aria-hidden="true" /></Link>
        </Button>
      </>}>仪表盘</PageTitle>
      <div className="ios-stack ui-dashboard">
        <Card className="ui-dashboard-card ui-outbound-status" data-connected={connected || undefined}>
          <div className="ui-status-body">
            <Link to="/home/connection" className="ui-dashboard-heading ui-status-heading"
              aria-label={`连接详情，${connected ? '已连接' : '未连接'}`}>
              <Activity aria-hidden="true" />状态
              <span className="ui-status-badge">
                {connected && <StatusDot tone="success" />}
                {connected ? '已连接' : '未连接'}
              </span>
            </Link>
            <div className="ui-route-and-control">
              <Link className="ui-route-link" to={routePath}>
                <span className="ios-detail">当前路由</span>
                <strong>{route}</strong>
                <ChevronRight className="size-4" aria-hidden="true" />
              </Link>
              {!primary && !connected ? (
                <Button asChild variant="plain"><Link to="/profiles/import?from=home">添加配置</Link></Button>
              ) : <Button className="ui-start-button" type="button" variant={connected ? 'primary' : 'plain'}
                aria-label={connected ? '断开' : '连接'} onClick={() => setConnected(!connected)}>
                {connected ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
              </Button>}
            </div>
            <div className="ui-status-facts">
              <Button className="ui-config-picker" type="button" variant="plain" onClick={() => setPanel('profiles')}>
                <span className="ios-detail">配置</span>
                <span className="ui-config-name">{primary?.name ?? '选择配置'}<ChevronDown className="size-4 shrink-0" aria-hidden="true" /></span>
              </Button>
              <div><span className="ios-detail block">出站模式</span><strong>{mode}</strong></div>
              <span className="ios-detail ui-sample-note">示例数据</span>
            </div>
          </div>
        </Card>
        {sections.filter((item) => available.includes(item)).map((item) => <div key={item}>{content[item]}</div>)}
      </div>
      {panel === 'layout' && <DashboardLayout items={sections} available={available} change={setSections} close={() => setPanel(null)} />}
      {panel === 'profiles' && (
        <IosSheet title="切换配置" onClose={() => setPanel(null)}>
          <IosGroupedSection>
            {profiles.map((profile) => <IosGroupLink key={profile.id} to="/profiles?from=home" label={profile.name}
              detail={profile.kind} trailing={applied.includes(profile.id) ? <span className="ios-detail text-success">已生效</span> : undefined} />)}
            <IosGroupLink to="/profiles/import?from=home" label="添加配置" icon={Plus} />
          </IosGroupedSection>
        </IosSheet>
      )}
      {(panel === 'memory' || panel === 'copy-ip') && (
        <ActionMenu title={panel === 'memory' ? '内存' : '内网 IP'} close={() => setPanel(null)} options={[
          { label: panel === 'memory' ? '示例释放完成' : '192.0.2.24', action: () => setPanel(null) },
        ]} />
      )}
    </>
  );
}

export function ConnectionDetails({ connected, mode, back = homeBack }: { connected: boolean; mode: ModeLabel; back?: typeof homeBack | undefined }) {
  const [probe, setProbe] = useState(false);
  const [copy, setCopy] = useState(false);
  return (
    <>
      <PageTitle back={back}>连接详情</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="状态">
          <IosGroupTile icon={ShieldCheck} label="连接" detail={connected ? '已连接' : '未连接'} />
          <IosGroupTile icon={SlidersHorizontal} label="出站模式" detail={mode} />
          <IosGroupTile icon={Cpu} label="内核" detail={connected ? '运行中' : '已停止'} />
        </IosGroupedSection>
        <IosGroupedSection title="出口与质量">
          <ActionRow icon={Zap} label="查看出口 IP 与连接质量" onClick={() => setProbe(true)} />
          {probe && <>
            <IosGroupTile label="出口 IP" detail="203.0.113.24" />
            <IosGroupTile label="往返延迟" detail="86 ms · 示例结果" />
            <ActionRow label="复制出口 IP" onClick={() => setCopy(true)} />
          </>}
        </IosGroupedSection>
        {copy && <p role="status" className="ios-detail">复制反馈示例</p>}
        <IosGroupedSection title="诊断">
          <IosGroupLink icon={CircleHelp} to="/settings/records/recent?from=connection" label="请求记录" />
          <IosGroupLink icon={ArrowDownUp} to="/settings/records/active?from=connection" label="活动连接" />
        </IosGroupedSection>
      </div>
    </>
  );
}
