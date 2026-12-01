import { Check, Ellipsis, Gauge, Layers3, LocateFixed, Search } from 'lucide-react';
import { useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection, LatencyBadge } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { useContextPress } from './components/use-context-press';
import { PageTitle } from './AppShell';
import type { NodeRow, Profile, ProxyGroup } from './sample-data';
import { proxyGroups } from './sample-data';
import { ActionMenu, FormSheet, IconAction, SearchBox, choice, field, homeBack, toggle, type FieldValues } from './view';

const layouts = ['页签', '展开', '列表'] as const;
type Layout = typeof layouts[number];
type NodeTarget = { group: ProxyGroup; node: NodeRow };
type NodePanel =
  | { kind: 'display' }
  | { kind: 'group'; group: ProxyGroup }
  | { kind: 'node' | 'detail' | 'local'; target: NodeTarget }
  | { kind: 'latency'; group: ProxyGroup; node?: NodeRow };

function nodeRowId(group: string, node: string) {
  return `node-${group}-${node}`;
}

function sortNodes(nodes: NodeRow[], sort: FieldValues['order'] | undefined) {
  if (sort === '按名称') return [...nodes].sort((a, b) => a.name.localeCompare(b.name, 'zh'));
  if (sort === '按延迟') return [...nodes].sort((a, b) => (a.delay ?? Infinity) - (b.delay ?? Infinity));
  return nodes;
}

export function Proxies({ profiles, applied, selected, onSelect }: {
  profiles: Profile[]; applied: string[]; selected: Readonly<Record<string, string>>;
  onSelect: (group: string, node: string) => void;
}) {
  const [params] = useSearchParams();
  const [layout, setLayout] = useState<Layout>('页签');
  const [activeGroup, setActiveGroup] = useState(params.get('group'));
  const [source, setSource] = useState(() => proxyGroups.find(({ id }) => id === params.get('group'))?.profile ?? applied[0] ?? '');
  const [query, setQuery] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const [panel, setPanel] = useState<NodePanel | null>(null);
  const [display, setDisplay] = useState<FieldValues>({});
  const [preferred, setPreferred] = useState<Record<string, string>>({});
  const [notice, setNotice] = useState<string>();
  const press = useContextPress<NodeTarget>((target) => setPanel({ kind: 'node', target }));
  const available = profiles.filter(({ id }) => applied.includes(id));
  const groups = proxyGroups.filter((item) => available.some((profile) => profile.id === item.profile));
  const selectedSource = available.some(({ id }) => id === source) ? source : available[0]?.id;
  const scoped = groups.filter((item) => item.profile === selectedSource);
  const current = scoped.find(({ id }) => id === activeGroup) ?? scoped[0];
  const visible = layout === '页签' ? (current ? [current] : []) : scoped;
  const selectedNode = current?.nodes.find((item) => item.id === selected[current.id]) ?? current?.nodes[0];
  const close = () => setPanel(null);

  function openSelected() {
    if (!current || !selectedNode) return;
    setQuery('');
    requestAnimationFrame(() => document.getElementById(nodeRowId(current.id, selectedNode.id))
      ?.scrollIntoView({ block: 'center', behavior: 'instant' }));
  }

  function groupContent(group: ProxyGroup) {
    const node = group.nodes.find((item) => item.id === selected[group.id]) ?? group.nodes[0];
    const term = query.trim().toLocaleLowerCase();
    const matching = group.nodes.filter((item) => (!term || item.name.toLocaleLowerCase().includes(term))
      && (!display.hideTimeout || item.delay !== null));
    const ordered = sortNodes(matching, display.order);
    const profile = profiles.find(({ id }) => id === group.profile);

    return (
      <IosGroupedSection key={group.id} title={layout === '页签' ? undefined : group.name}>
        {layout !== '页签' && <div className="ios-tile ui-proxy-group">
          <div className="ios-tile-label">
            <span className="ios-detail block">{profile?.name} · {group.behavior}</span>
          </div>
          <IconAction icon={Gauge} label={`测速${group.name}`} onClick={() => setPanel({ kind: 'latency', group })} />
          <IconAction icon={Ellipsis} label={`${group.name}的更多操作`} onClick={() => setPanel({ kind: 'group', group })} />
        </div>}
        {ordered.length ? ordered.map((item) => {
          const checked = node?.id === item.id;
          const target = { group, node: item };
          return (
            <div key={item.id} className="ui-node-entry" data-compact={display.size === '紧凑' || undefined}>
              <button type="button" className="ui-node-pick ios-interactive ios-context-target"
                id={nodeRowId(group.id, item.id)} aria-pressed={checked} onClick={() => onSelect(group.id, item.id)} {...press(target)}>
                <span className="ui-node-name">
                  {display.icons !== false && <span className="ios-dot" aria-hidden="true" />}
                  <span className="min-w-0 wrap-anywhere">
                    <span className="block font-medium">{item.name}</span>
                    {display.style !== '简洁' && <span className="ios-detail block">{item.protocol}{preferred[group.id] === item.id ? ' · 首选' : ''}</span>}
                  </span>
                </span>
                <span className="ui-node-delay"><LatencyBadge delay={item.delay} /></span>
                <span className="ui-node-mark" aria-hidden="true">{checked && <Check className="size-4 text-accent" />}</span>
              </button>
              <IconAction icon={Ellipsis} label={`更多操作，${item.name}`} onClick={() => setPanel({ kind: 'node', target })} />
            </div>
          );
        }) : <div className="ios-tile ios-detail">{query ? '没有匹配的节点' : '暂无可显示节点'}</div>}
      </IosGroupedSection>
    );
  }

  return (
    <>
      <PageTitle back={params.get('from') === 'home' ? homeBack : undefined} actions={<>
        <IconAction icon={Search} label={searchOpen ? '关闭节点搜索' : '搜索节点'}
          onClick={() => { if (searchOpen) setQuery(''); setSearchOpen(!searchOpen); }} />
        {current && <IconAction icon={Gauge} label="测速当前分组" onClick={() => setPanel({ kind: 'latency', group: current })} />}
        <IconAction icon={LocateFixed} label="定位已选节点" onClick={openSelected} disabled={!selectedNode} />
        <IconAction icon={Ellipsis} label="代理显示设置" onClick={() => setPanel({ kind: 'display' })} />
      </>}>代理</PageTitle>
      <div className="ios-stack">
        {available.length ? <>
          {available.length > 1 && <label className="ui-source-select">
            <Layers3 aria-hidden="true" />
            <span className="sr-only">配置来源</span>
            <select className="ios-field" value={selectedSource} onChange={(event) => { setSource(event.target.value); setActiveGroup(null); }}>
              {available.map(({ id, name }) => <option value={id} key={id}>{name}</option>)}
            </select>
          </label>}
          {scoped.length > 0 && <>
            {layout === '页签' && (
              <div className="ui-chip-strip" role="group" aria-label="策略组">
                {scoped.map(({ id, name }) => <Button key={id} type="button" variant="plain" className="ui-chip"
                  aria-pressed={current?.id === id} onClick={() => setActiveGroup(id)}>{name}</Button>)}
              </div>
            )}
            {searchOpen && <SearchBox label="搜索节点" value={query} change={setQuery} autoFocus />}
          </>}
          {notice && <p role="status" className="ios-detail">{notice}</p>}
          {visible.map(groupContent)}
          {!scoped.length && <IosGroupedSection><IosGroupTile label="暂无可用代理组" detail="可以在配置中查看策略组。" /></IosGroupedSection>}
        </> : <IosGroupedSection>
          <IosGroupTile label="暂无生效配置" detail="启用配置后可查看代理组。" icon={Layers3} />
          <Button asChild variant="plain"><Link to="/profiles">前往配置</Link></Button>
        </IosGroupedSection>}
      </div>
      {panel?.kind === 'display' && <FormSheet title="代理显示设置" close={close} initial={{ ...display, layout }}
        groups={[{ title: '列表', fields: [
          choice('layout', '布局', layouts),
          choice('order', '排序', ['配置顺序', '按名称', '按延迟']),
          choice('style', '显示风格', ['详细', '简洁']),
          choice('size', '列表尺寸', ['标准', '紧凑']),
          toggle('icons', '显示节点图标', true),
          toggle('hideTimeout', '隐藏超时节点'),
        ] }]} save={(values) => {
          const next = layouts.find((item) => item === values.layout);
          if (next) setLayout(next);
          setDisplay(values);
          close();
        }} />}
      {panel?.kind === 'group' && <ActionMenu title={panel.group.name} close={close} options={[
        { label: '测速', action: () => setPanel({ kind: 'latency', group: panel.group }) },
        { label: '定位已选', action: () => { close(); openSelected(); } },
        { label: '显示设置', action: () => setPanel({ kind: 'display' }) },
      ]} />}
      {panel?.kind === 'node' && <ActionMenu title={panel.target.node.name} close={close} options={[
        { label: '选择节点', action: () => { onSelect(panel.target.group.id, panel.target.node.id); close(); } },
        { label: '设为首选', action: () => { setPreferred({ ...preferred, [panel.target.group.id]: panel.target.node.id }); close(); } },
        { label: '测速', action: () => setPanel({ kind: 'latency', group: panel.target.group, node: panel.target.node }) },
        { label: '节点详情', action: () => setPanel({ kind: 'detail', target: panel.target }) },
        { label: '添加到本地代理', action: () => setPanel({ kind: 'local', target: panel.target }) },
      ]} />}
      {panel?.kind === 'detail' && <IosSheet title={panel.target.node.name} onClose={close}>
        <IosGroupedSection title="节点详情">
          <IosGroupTile label="协议" detail={panel.target.node.protocol} />
          <IosGroupTile label="所属策略组" detail={panel.target.group.name} />
          <IosGroupTile label="延迟" trailing={<LatencyBadge delay={panel.target.node.delay} />} />
          <IosGroupLink to={`/profiles/${panel.target.group.profile}?from=nodes`} label="查看所属配置" />
        </IosGroupedSection>
      </IosSheet>}
      {panel?.kind === 'latency' && <IosSheet title="测速结果" onClose={close}>
        <IosGroupedSection title="示例延迟">
          {(panel.node ? [panel.node] : panel.group.nodes).map((item) => (
            <IosGroupTile key={item.id} label={item.name} trailing={<LatencyBadge delay={item.delay} />} />
          ))}
        </IosGroupedSection>
      </IosSheet>}
      {panel?.kind === 'local' && <FormSheet title="添加到本地代理" close={close}
        groups={[{ title: '节点', fields: [field('name', '名称', panel.target.node.name), field('address', '地址', 'node.example:443')] }]}
        save={() => { setNotice('已展示添加节点后的反馈'); close(); }} />}
    </>
  );
}
