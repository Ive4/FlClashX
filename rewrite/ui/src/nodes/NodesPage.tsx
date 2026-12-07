import { Activity, Cable, Check, Ellipsis, Layers3, LoaderCircle, LocateFixed, Search } from 'lucide-react';
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { Link, useSearchParams } from 'react-router';

import { contractError, newRequestId, type AppClient } from '../api/bridge';
import type {
  GroupRef, NodeGroup, NodeRef, ProfileId, ProfileRevision, ReadRequest, RuntimeAction, SessionId,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection, IosGroupTile, LatencyBadge } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { useContextPress } from '../components/ui/use-context-press';
import { profileListRequest } from '../profiles/profile-activation';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
import { NodeDisplayOptions, readNodeDisplay, saveNodeDisplay, type NodeDisplay } from './NodeDisplayOptions';
import './nodes.css';

type NodesPageProps = {
  client: AppClient;
  session: SessionId | null;
  enabled: boolean;
  ready: boolean;
  runningRevision: ProfileRevision | null;
  primaryId: ProfileId | null;
};

type NodeAction = Extract<RuntimeAction, { kind: 'selectNode' | 'testDelay' }>;
type GroupRead = { kind: 'loading' | 'ready' | 'error'; groups: NodeGroup[] };
const detailRequest = { kind: 'runtime', query: { kind: 'detail' } } satisfies ReadRequest;
const readInterval = 15_000;
const nameOrder = new Intl.Collator('zh', { numeric: true });

function groupKey(group: GroupRef) {
  return JSON.stringify([group.sourceId, group.name]);
}

function sameGroup(left: GroupRef, right: GroupRef) {
  return left.sourceId === right.sourceId && left.name === right.name;
}

function actionGroup(action: NodeAction) {
  if (action.kind === 'selectNode') return action.node.group;
  return action.target.kind === 'group' ? action.target.group : action.target.node.group;
}

function SpeedIcon({ busy }: { busy: boolean }) {
  return busy
    ? <LoaderCircle className="size-4 shrink-0 motion-safe:animate-spin" aria-hidden="true" />
    : <Activity className="size-4 shrink-0" aria-hidden="true" />;
}

function NodeList({
  entry, title, sourceLabel, query, display, reveal, selectedButton, enabled, busy, measuring, error, send,
}: {
  entry: NodeGroup;
  title: string;
  sourceLabel: string | undefined;
  query: string;
  display: NodeDisplay;
  reveal: boolean;
  selectedButton: RefObject<HTMLButtonElement | null> | undefined;
  enabled: boolean;
  busy: boolean;
  measuring: boolean;
  error: string | undefined;
  send: (action: NodeAction) => void;
}) {
  const [shortcut, setShortcut] = useState<NodeRef | null>(null);
  const contextPress = useContextPress(setShortcut);
  const samples = useMemo(() => entry.nodes.filter(({ node }) => sameGroup(node.group, entry.group)), [entry.nodes, entry.group]);
  const term = query.trim().toLocaleLowerCase();
  const selectedName = entry.selected && sameGroup(entry.selected.group, entry.group) ? entry.selected.name : null;
  const { order, hideUnmeasured } = display;
  const visible = useMemo(() => {
    const matching = samples.filter(({ node, delayMs }) => (
      (!term || node.name.toLocaleLowerCase().includes(term))
      && (!hideUnmeasured || !!delayMs || (reveal && node.name === selectedName))
    ));
    if (order === 'name') matching.sort((left, right) => nameOrder.compare(left.node.name, right.node.name));
    if (order === 'delay') {
      const unmeasured = Number.MAX_SAFE_INTEGER;
      matching.sort((left, right) => (left.delayMs || unmeasured) - (right.delayMs || unmeasured));
    }
    return matching;
  }, [samples, term, order, hideUnmeasured, reveal, selectedName]);
  const shortcutSample = shortcut && samples.find(({ node }) => node.name === shortcut.name);

  return (
    <IosGroupedSection title={title}>
      {display.layout === 'expanded' && <div className="ios-tile node-group-tools">
        {title === entry.group.name && <span className="ios-tile-label ios-detail">{sourceLabel}</span>}
        <Button variant="plain" className="ml-auto" aria-label={`测速${title}`} disabled={!enabled || busy || !samples.length}
          onClick={() => send({ kind: 'testDelay', target: { kind: 'group', group: entry.group } })}>
          <SpeedIcon busy={measuring} />测速
        </Button>
      </div>}
      {visible.length ? (
        <ul className="node-grid" data-density={display.density}>
          {visible.map(({ node, delayMs }) => {
            const selected = selectedName === node.name;
            return (
              <li className="node-row" key={node.name}>
                <button
                  className="ios-interactive ios-context-target node-option"
                  type="button"
                  aria-pressed={selected}
                  disabled={!enabled || busy}
                  ref={selected ? selectedButton : undefined}
                  {...contextPress(node)}
                  onClick={() => {
                    if (!selected) send({ kind: 'selectNode', node });
                  }}
                >
                  <span className="node-name font-medium">
                    {display.icons && <span className="ios-dot" aria-hidden="true" />}
                    <span className="node-name-text">{node.name}</span>
                  </span>
                  <span className="node-card-footer">
                    <LatencyBadge delay={delayMs} />
                    {selected && <Check className="size-4 shrink-0 text-accent" aria-hidden="true" />}
                  </span>
                </button>
                <Button
                  variant="icon"
                  className="node-more"
                  aria-label={`更多操作，${node.name}`}
                  aria-haspopup="dialog"
                  disabled={!enabled || busy}
                  onClick={() => setShortcut(node)}
                ><Ellipsis className="size-5" aria-hidden="true" /></Button>
              </li>
            );
          })}
        </ul>
      ) : <p className="ios-tile text-muted" role="status">{samples.length ? '没有匹配的节点。' : '此策略组没有节点。'}</p>}
      {shortcutSample && (
        <IosSheet title={shortcutSample.node.name} onClose={() => setShortcut(null)}>
          {error && <p role="alert" className="mb-2 text-error">{error}</p>}
          <div className="grid gap-2">
            <IosGroupedSection>
              <IosGroupTile label="所属策略组" detail={entry.group.name} />
              {sourceLabel && <IosGroupTile label="所属配置" detail={sourceLabel} />}
            </IosGroupedSection>
            <p className="ios-tile justify-between text-muted" aria-live="polite">
              <span>延迟</span>
              <LatencyBadge delay={shortcutSample.delayMs} />
            </p>
            <Button
              variant="outline"
              aria-label="测速"
              aria-busy={measuring}
              disabled={!enabled || busy}
              onClick={() => send({ kind: 'testDelay', target: { kind: 'node', node: shortcutSample.node } })}
            >
              <SpeedIcon busy={measuring} />{measuring ? '测速中' : '测速'}
            </Button>
          </div>
        </IosSheet>
      )}
    </IosGroupedSection>
  );
}

function NodesForRun({ client, session, enabled, ready, runningRevision, primaryId }: NodesPageProps) {
  const [params, setParams] = useSearchParams();
  const [read, setRead] = useState<GroupRead>({ kind: 'loading', groups: [] });
  const [retryIndex, setRetryIndex] = useState(0);
  const [query, setQuery] = useState<string | null>(null);
  const [display, setDisplay] = useState(readNodeDisplay);
  const [displayOpen, setDisplayOpen] = useState(false);
  const [locateCount, setLocateCount] = useState(0);
  const [reveal, setReveal] = useState(false);
  const [operation, setOperation] = useState<NodeAction | null>(null);
  const [error, setError] = useState<{ group: string; message: string }>();
  const selectedButton = useRef<HTMLButtonElement>(null);
  const pending = useRef(false);
  const confirmation = useRef(0);
  const canRead = enabled && ready && session !== null;

  useLayoutEffect(() => {
    if (locateCount === 0 || !selectedButton.current) return;
    selectedButton.current.scrollIntoView({ block: 'center', behavior: 'instant' });
    selectedButton.current.focus({ preventScroll: true });
  }, [locateCount]);

  useEffect(() => {
    if (!canRead) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function refresh() {
      const before = confirmation.current;
      try {
        const answer = await client.read(detailRequest);
        if (answer.kind !== 'runtime' || answer.detail.state.config.runningRevision !== runningRevision) {
          throw contractError('stale_session', true);
        }
        if (!disposed && confirmation.current === before) {
          setRead({ kind: 'ready', groups: answer.detail.groups });
        }
      } catch {
        if (!disposed && confirmation.current === before) setRead((previous) => ({ ...previous, kind: 'error' }));
      } finally {
        if (!disposed) timer = setTimeout(refresh, readInterval);
      }
    }

    void refresh();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [client, canRead, retryIndex, runningRevision]);

  const requestedSource = params.get('source');
  const requestedGroup = params.get('group');
  const sourceIds = new Set(read.groups.map(({ group }) => group.sourceId));
  const requestedScope = params.get('scope');
  const scope = [...sourceIds].find((id) => id === requestedScope);
  const scoped = scope ? read.groups.filter(({ group }) => group.sourceId === scope) : read.groups;
  const active = scoped.find(({ group }) => group.sourceId === requestedSource && group.name === requestedGroup)
    ?? scoped.find(({ group }) => group.sourceId === primaryId)
    ?? scoped[0];
  const activeKey = active && groupKey(active.group);
  const duplicateNames = new Set<string>();
  const names = new Set<string>();
  for (const { group } of read.groups) {
    if (names.has(group.name)) duplicateNames.add(group.name);
    names.add(group.name);
  }
  const profiles = useAppRead(client, profileListRequest, session, {
    enabled: canRead && read.groups.length > 0,
  });
  const profileList = profiles.kind === 'success' && profiles.reply.kind === 'profiles' && profiles.reply.reply.kind === 'list'
    ? profiles.reply.reply.list.profiles
    : [];
  const labels = new Map(profileList.map((profile) => [profile.id, profile.label]));
  const repeatedLabels = new Set<string>();
  const seenLabels = new Set<string>();
  for (const { label } of profileList) {
    if (seenLabels.has(label)) repeatedLabels.add(label);
    seenLabels.add(label);
  }
  const measuring = operation?.kind === 'testDelay';
  const canWrite = canRead && read.kind === 'ready';
  const activeError = error?.group === activeKey ? error?.message : undefined;
  const canLocate = canWrite && !!active?.selected && !operation;
  const expanded = display.layout === 'expanded';
  const showGroups = !expanded && scoped.length > 0;

  function sourceLabel(id: ProfileId) {
    const label = labels.get(id);
    return label && !repeatedLabels.has(label) ? label : `${label || '来源'} · ${id}`;
  }

  function groupTitle(group: GroupRef) {
    return duplicateNames.has(group.name) ? `${group.name} · ${sourceLabel(group.sourceId)}` : group.name;
  }

  function selectSource(id: string) {
    setReveal(false);
    setParams((previous) => {
      const next = new URLSearchParams(previous);
      if (id) next.set('scope', id);
      else next.delete('scope');
      if (id && id !== active?.group.sourceId) {
        next.delete('source');
        next.delete('group');
      }
      return next;
    }, { replace: true });
  }

  function selectGroup(group: GroupRef) {
    if (activeKey === groupKey(group)) return;
    setReveal(false);
    setParams((previous) => {
      const next = new URLSearchParams(previous);
      next.set('source', group.sourceId);
      next.set('group', group.name);
      return next;
    }, { replace: true });
  }

  function locate() {
    setQuery((previous) => previous === null ? null : '');
    setReveal(true);
    setLocateCount((previous) => previous + 1);
  }

  async function send(action: NodeAction) {
    if (!canWrite || pending.current) return;
    const targetGroup = actionGroup(action);
    if (expanded) selectGroup(targetGroup);
    pending.current = true;
    setOperation(action);
    setError(undefined);
    try {
      const answer = await client.write({ requestId: newRequestId(), action: { kind: 'runtime', action } });
      if (answer.kind !== 'runtime' || answer.reply.kind !== 'core') throw contractError('validation_failed');
      const result = answer.reply.reply;
      if (result.kind !== 'nodeSelected' && result.kind !== 'delay') throw contractError('validation_failed');
      const samples = result.kind === 'delay'
        ? new Map(result.samples
          .filter(({ node }) => sameGroup(node.group, targetGroup)
            && (action.kind === 'testDelay' && (action.target.kind === 'group' || node.name === action.target.node.name)))
          .map(({ node, delayMs }) => [node.name, delayMs]))
        : new Map<string, number | null>();
      confirmation.current++;
      setRead((previous) => ({
        ...previous,
        groups: previous.groups.map((entry) => {
          if (!sameGroup(entry.group, targetGroup)) return entry;
          if (result.kind === 'nodeSelected') return { ...entry, selected: result.node };
          return {
            ...entry,
            nodes: entry.nodes.map((sample) => {
              const delay = samples.get(sample.node.name);
              return delay === undefined ? sample : { ...sample, delayMs: delay };
            }),
          };
        }),
      }));
    } catch (reason) {
      setError({ group: groupKey(targetGroup), message: errorMessage(reason) });
    } finally {
      pending.current = false;
      setOperation(null);
    }
  }

  return (
    <>
      <PageTitle back={params.get('from') === 'home' ? { to: '/home', label: '仪表盘' } : undefined} actions={(
        <>
          {active && <Button
            variant="icon"
            aria-label={query === null ? '搜索节点' : '关闭节点搜索'}
            aria-expanded={query !== null}
            onClick={() => {
              setReveal(false);
              setQuery(query === null ? '' : null);
            }}
          ><Search className="size-5" aria-hidden="true" /></Button>}
          <Button
            variant="icon"
            aria-label="一键测速"
            title="一键测速"
            aria-busy={measuring}
            disabled={!active?.nodes.length || !canWrite || pending.current}
            onClick={() => active && void send({ kind: 'testDelay', target: { kind: 'group', group: active.group } })}
          >
            <SpeedIcon busy={measuring} />
          </Button>
          <Button variant="icon" aria-label="定位已选节点" title="定位已选节点" disabled={!canLocate} onClick={locate}>
            <LocateFixed className="size-5" aria-hidden="true" />
          </Button>
          <Button variant="icon" aria-label="代理显示设置" title="代理显示设置" aria-haspopup="dialog"
            onClick={() => setDisplayOpen(true)}>
            <Ellipsis className="size-5" aria-hidden="true" />
          </Button>
        </>
      )}>代理</PageTitle>
      <div className="ios-stack node-workspace" data-group-picker={showGroups || undefined}>
        {sourceIds.size > 1 && <label className="node-source">
          <Layers3 className="size-4" aria-hidden="true" />
          <span className="sr-only">配置来源</span>
          <select className="ios-field" value={scope ?? ''} onChange={(event) => selectSource(event.target.value)}>
            <option value="">全部配置</option>
            {[...sourceIds].map((id) => <option key={id} value={id}>{sourceLabel(id)}</option>)}
          </select>
        </label>}
        {showGroups && (
          <div className="node-groups" data-layout={display.layout} role="group" aria-label="策略组">
            {scoped.map(({ group }) => {
              const key = groupKey(group);
              return (
                <Button
                  className="node-group-tab"
                  key={key}
                  variant="plain"
                  aria-pressed={key === activeKey}
                  onClick={() => selectGroup(group)}
                >
                  <span className="block">{group.name}</span>
                  {duplicateNames.has(group.name) && <span className="ios-detail block">{sourceLabel(group.sourceId)}</span>}
                </Button>
              );
            })}
          </div>
        )}
        <div className="ios-stack">
          {active && query !== null && <label className="node-search">
            <Search className="size-4" aria-hidden="true" />
            <input type="search" aria-label="搜索节点" placeholder="搜索节点" autoFocus value={query}
              onChange={(event) => {
                setReveal(false);
                setQuery(event.target.value);
              }} />
          </label>}
          {read.kind === 'error' && canRead && (
            <IosGroupedSection>
              <p role="alert" className="ios-tile text-error">无法读取代理组。</p>
              <div className="px-2">
                <Button variant="plain" onClick={() => setRetryIndex((value) => value + 1)}>重新读取</Button>
              </div>
            </IosGroupedSection>
          )}
          {!canRead && active && <p className="ios-detail" role="status">宿主暂不可用，显示上次读取的节点。</p>}
          {activeError && <p role="alert" className="text-error">{activeError}</p>}
          {active ? (
            (expanded ? scoped : [active]).map((entry) => {
              const key = groupKey(entry.group);
              const current = key === activeKey;
              const measured = operation?.kind === 'testDelay' && sameGroup(actionGroup(operation), entry.group);
              return <NodeList key={key} entry={entry}
                title={expanded ? groupTitle(entry.group) : '节点'} sourceLabel={sourceLabel(entry.group.sourceId)}
                query={query ?? ''} display={display} reveal={current && reveal}
                selectedButton={current ? selectedButton : undefined}
                enabled={canWrite} busy={operation !== null} measuring={measured}
                error={error?.group === key ? error?.message : undefined}
                send={(action) => void send(action)} />;
            })
          ) : read.kind !== 'error' && (
            <IosGroupedSection>
              <div className="ios-tile">
                <span className="ios-icon-tile"><Cable className="size-4" aria-hidden="true" /></span>
                <p className="ios-tile-label text-muted" role="status">
                  {canRead ? read.kind === 'loading' ? '正在读取代理组' : '当前没有代理组' : '连接后可选择节点'}
                </p>
                {!canRead && <Button asChild variant="plain"><Link to="/home">概览</Link></Button>}
              </div>
            </IosGroupedSection>
          )}
        </div>
      </div>
      {displayOpen && <NodeDisplayOptions value={display} onSave={(next) => {
        saveNodeDisplay(next);
        setDisplay(next);
        setReveal(false);
        setDisplayOpen(false);
      }} onClose={() => setDisplayOpen(false)} />}
    </>
  );
}

export const NodesPage = memo(function NodesPage(props: NodesPageProps) {
  return <NodesForRun key={JSON.stringify([props.session, props.runningRevision, props.ready])} {...props} />;
});
