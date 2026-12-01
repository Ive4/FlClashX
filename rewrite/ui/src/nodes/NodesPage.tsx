import { Activity, Cable, Check, Ellipsis, LoaderCircle, Search } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import { contractError, newRequestId, type AppClient } from '../api/bridge';
import type {
  GroupRef, NodeGroup, NodeRef, ProfileId, ProfileRevision, ReadRequest, RuntimeAction, SessionId,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection, LatencyBadge } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { useContextPress } from '../components/ui/use-context-press';
import { profileListRequest } from '../profiles/ProfilePicker';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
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
  entry, query, enabled, busy, measuring, error, send,
}: {
  entry: NodeGroup;
  query: string;
  enabled: boolean;
  busy: boolean;
  measuring: boolean;
  error: string | undefined;
  send: (action: NodeAction) => void;
}) {
  const [shortcut, setShortcut] = useState<NodeRef | null>(null);
  const contextPress = useContextPress(setShortcut);
  const samples = entry.nodes.filter(({ node }) => sameGroup(node.group, entry.group));
  const term = query.trim().toLocaleLowerCase();
  const visible = term ? samples.filter(({ node }) => node.name.toLocaleLowerCase().includes(term)) : samples;
  const shortcutSample = shortcut && samples.find(({ node }) => node.name === shortcut.name);
  const selectedName = entry.selected && sameGroup(entry.selected.group, entry.group) ? entry.selected.name : null;

  return (
    <IosGroupedSection title="节点">
      {visible.length ? (
        <ul className="ios-list">
          {visible.map(({ node, delayMs }) => {
            const selected = selectedName === node.name;
            return (
              <li className="node-row" key={node.name}>
                <button
                  className="ios-tile ios-interactive ios-context-target node-option"
                  type="button"
                  aria-pressed={selected}
                  disabled={!enabled || busy}
                  {...contextPress(node)}
                  onClick={() => {
                    if (!selected) send({ kind: 'selectNode', node });
                  }}
                >
                  <span className="node-name font-medium">{node.name}</span>
                  <span className="node-selected-indicator" aria-hidden="true">
                    {selected && <Check className="size-4 text-accent" />}
                  </span>
                  <span className="node-latency"><LatencyBadge delay={delayMs} /></span>
                </button>
                <Button
                  variant="icon"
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
  const [operation, setOperation] = useState<NodeAction | null>(null);
  const [error, setError] = useState<{ group: string; message: string }>();
  const pending = useRef(false);
  const confirmation = useRef(0);
  const canRead = enabled && ready && session !== null;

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
  const active = read.groups.find(({ group }) => group.sourceId === requestedSource && group.name === requestedGroup)
    ?? read.groups.find(({ group }) => group.sourceId === primaryId)
    ?? read.groups[0];
  const activeKey = active && groupKey(active.group);
  const duplicateNames = new Set<string>();
  const names = new Set<string>();
  for (const { group } of read.groups) {
    if (names.has(group.name)) duplicateNames.add(group.name);
    names.add(group.name);
  }
  const profiles = useAppRead(client, profileListRequest, session, {
    enabled: canRead && duplicateNames.size > 0,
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

  function selectGroup(group: GroupRef) {
    if (activeKey === groupKey(group)) return;
    setParams((previous) => {
      const next = new URLSearchParams(previous);
      next.set('source', group.sourceId);
      next.set('group', group.name);
      return next;
    }, { replace: true });
  }

  async function send(action: NodeAction) {
    if (!canWrite || pending.current) return;
    const targetGroup = actionGroup(action);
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
      <PageTitle actions={(
        <>
          {active && <Button
            variant="icon"
            aria-label={query === null ? '搜索节点' : '关闭节点搜索'}
            aria-expanded={query !== null}
            onClick={() => setQuery(query === null ? '' : null)}
          ><Search className="size-5" aria-hidden="true" /></Button>}
          <Button
            variant="outline"
            aria-label="一键测速"
            aria-busy={measuring}
            disabled={!active?.nodes.length || !canWrite || pending.current}
            onClick={() => active && void send({ kind: 'testDelay', target: { kind: 'group', group: active.group } })}
          >
            <SpeedIcon busy={measuring} />{measuring ? '测速中' : '一键测速'}
          </Button>
        </>
      )}>代理</PageTitle>
      <div className="ios-stack">
        {active && query !== null && <input
          className="ios-field w-full"
          type="search"
          aria-label="搜索节点"
          placeholder="搜索节点"
          autoFocus
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />}
        {read.groups.length > 0 && (
          <div className="node-groups" role="group" aria-label="策略组">
            {read.groups.map(({ group }) => {
              const key = groupKey(group);
              const label = labels.get(group.sourceId);
              const source = label && !repeatedLabels.has(label) ? label : `${label || '来源'} · ${group.sourceId}`;
              return (
                <Button
                  className="node-group-tab"
                  key={key}
                  variant="plain"
                  aria-pressed={key === activeKey}
                  onClick={() => selectGroup(group)}
                >
                  <span className="block">{group.name}</span>
                  {duplicateNames.has(group.name) && <span className="ios-detail block">{source}</span>}
                </Button>
              );
            })}
          </div>
        )}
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
          <NodeList
            key={activeKey}
            entry={active}
            query={query ?? ''}
            enabled={canWrite}
            busy={operation !== null}
            measuring={measuring}
            error={activeError}
            send={(action) => void send(action)}
          />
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
    </>
  );
}

export const NodesPage = memo(function NodesPage(props: NodesPageProps) {
  return <NodesForRun key={JSON.stringify([props.session, props.runningRevision, props.ready])} {...props} />;
});
