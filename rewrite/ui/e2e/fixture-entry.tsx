import { createRoot } from 'react-dom/client';

import scenarios from '../../fixtures/v1/scenarios.json';
import { contractError, parseEvent, parseSnapshot } from '../src/api/bridge';
import type {
  AppSnapshot, IntentDisposition, ReadReply, ReadRequest, RuntimeDelta, TakeoverState, WriteReply, WriteRequest,
} from '../src/api/generated';
import { MockAppClient } from '../src/api/mock';
import { App } from '../src/shell/App';
import '../src/shell/theme.css';

const fixtureName = new URLSearchParams(window.location.search).get('fixture');
const receiptFirst = fixtureName === 'receiptFirst' || fixtureName === 'startOverlapsStop'
  || fixtureName === 'failedWithTakeover';
const empty = parseSnapshot(scenarios.noConfiguration);
const connected = parseSnapshot({
  ...scenarios.twoSourceSuccess,
  state: {
    ...scenarios.twoSourceSuccess.state,
    core: {
      ...scenarios.twoSourceSuccess.state.core,
      selectedNodes: [
        { group: { sourceId: '9007199254740995', name: '自动选择' }, name: '香港 01' },
        { group: { sourceId: '9007199254740993', name: '自动选择' }, name: '东京 02' },
      ],
      traffic: {
        downloadBytes: '18700000', uploadBytes: '2940000', downloadRate: '3600000', uploadRate: '520000',
      },
    },
  },
});
const disconnected: AppSnapshot = {
  ...connected,
  state: {
    ...empty.state,
    config: {
      ...connected.state.config, runningRevision: null, latestApply: null, activeSourceIds: [],
    },
  },
};

function withTakeover(takeover: Partial<TakeoverState>): AppSnapshot {
  return { ...connected, state: { ...connected.state, takeover: { ...empty.state.takeover, ...takeover } } };
}

function initialSnapshot(): AppSnapshot {
  switch (fixtureName) {
    case 'empty': return empty;
    case 'denied': return parseSnapshot(scenarios.permissionDenied);
    case 'rollback': return parseSnapshot(scenarios.replacementFailed);
    case 'receiptFirst':
    case 'startOverlapsStop':
    case 'start':
    case 'permission': return disconnected;
    case 'ambiguous': return connected;
    case 'connected': return {
      ...connected,
      state: {
        ...connected.state,
        core: { ...connected.state.core, selectedNodes: connected.state.core.selectedNodes.slice(0, 1) },
      },
    };
    case 'local': return withTakeover({ localListener: 'on' });
    case 'partial': return withTakeover({ localListener: 'on', systemProxy: 'failed', tun: 'on' });
    case 'failedWithTakeover': {
      const snapshot = withTakeover({ localListener: 'on', systemProxy: 'failed', tun: 'on' });
      return { ...snapshot, state: { ...snapshot.state, phase: { kind: 'failed', error: contractError('network_unavailable', true) } } };
    }
    case 'takeoverFailed': return withTakeover({ localListener: 'on', systemProxy: 'failed' });
    default: throw new Error(`Unknown FlClashX browser fixture: ${fixtureName}`);
  }
}

const initial = initialSnapshot();
function fixtureNodes() {
  const [hongKong, tokyo] = connected.state.core.selectedNodes;
  if (!hongKong || !tokyo) throw new Error('Fixture nodes are missing');
  return { hongKong, tokyo };
}

const { hongKong, tokyo } = fixtureNodes();
const zero = empty.state.core.traffic.downloadBytes;
const profileRevision = disconnected.state.config.savedRevision;
if (!profileRevision) throw new Error('Fixture revision is missing');
const primary = { id: hongKong.group.sourceId, label: '青屿网络', draftRevision: profileRevision };
const secondary = { ...primary, id: tokyo.group.sourceId, label: '星河网络' };

async function read(request: ReadRequest): Promise<ReadReply> {
  switch (request.kind) {
    case 'runtime': return {
      kind: 'runtime',
      detail: {
        state: (await client.snapshot()).state,
        groups: [
          { group: hongKong.group, selected: hongKong, nodes: [{ node: hongKong, delayMs: 32 }] },
          { group: tokyo.group, selected: tokyo, nodes: [{ node: tokyo, delayMs: 71 }] },
        ],
      },
    };
    case 'profiles': return {
      kind: 'profiles',
      reply: {
        kind: 'list',
        list: {
          enabledIds: [primary.id, secondary.id],
          profiles: [
            { ...primary, format: 'yaml' },
            { ...secondary, format: 'yaml' },
          ],
        },
      },
    };
    case 'records': return {
      kind: 'records',
      reply: {
        kind: 'page',
        page: {
          completeness: 'complete',
          cursor: null,
          rows: fixtureName === 'connected' ? [
            { id: 'github', destination: 'github.com', node: hongKong },
            { id: 'apple', destination: 'apple.com', node: tokyo },
            { id: 'wikipedia', destination: 'wikipedia.org', node: { group: hongKong.group, name: 'DIRECT' } },
          ].map((row) => ({
            ...row, kind: 'connection', active: false, applicationId: null,
            downloaded: zero, uploaded: zero, observedAt: '2026-11-30T02:38:00Z',
          })) : [],
        },
      },
    };
    default: throw contractError('unsupported_config');
  }
}

let cursor = initial.cursor;
let latestRequest: WriteRequest['requestId'] | undefined;

function emit(delta: RuntimeDelta) {
  const event = parseEvent({
    version: initial.version,
    cursor: { ...cursor, sequence: String(BigInt(cursor.sequence) + 1n) },
    previousSequence: cursor.sequence,
    delta,
  });
  cursor = event.cursor;
  client.emit(event);
}

function started() {
  emit({ kind: 'applied', core: connected.state.core, config: connected.state.config });
  emit({ kind: 'phase', phase: { kind: 'running' } });
}

function stopped() {
  emit({ kind: 'phase', phase: { kind: 'stopping' } });
  emit({ kind: 'takeover', takeover: empty.state.takeover });
  emit({ kind: 'applied', core: disconnected.state.core, config: disconnected.state.config });
  emit({ kind: 'phase', phase: { kind: 'stopped' } });
}

async function write({ requestId, action }: WriteRequest): Promise<WriteReply> {
  if (action.kind === 'native' && action.action.kind === 'openPermission') {
    return { kind: 'native', reply: { kind: 'permission', capability: action.action.capability, granted: false } };
  }
  if (action.kind !== 'runtime' || action.action.kind !== 'setConnection') throw contractError('unsupported_config');
  latestRequest = requestId;
  let disposition: IntentDisposition = 'applied';

  if (receiptFirst) {
    const { running } = action.action;
    if (fixtureName === 'startOverlapsStop' && !running) {
      started();
      emit({ kind: 'takeover', takeover: connected.state.takeover });
    }
    window.addEventListener('flclash:e2e:confirm', () => {
      if (latestRequest !== requestId) return;
      if (running) {
        started();
        emit({ kind: 'takeover', takeover: connected.state.takeover });
      } else {
        stopped();
      }
    }, { once: true });
    requestAnimationFrame(() => {
      document.documentElement.dataset.receipt = running ? 'start' : 'stop';
    });
  } else if (!action.action.running) {
    stopped();
  } else if (fixtureName === 'permission') {
    emit({ kind: 'phase', phase: { kind: 'awaitingPermission', capability: 'systemProxy' } });
    await new Promise<void>((resolve) => window.addEventListener('flclash:e2e:confirm', () => resolve(), { once: true }));
    if (latestRequest === requestId) {
      started();
      emit({ kind: 'takeover', takeover: connected.state.takeover });
    } else {
      disposition = 'superseded';
    }
  } else {
    started();
  }
  return { kind: 'runtime', reply: { kind: 'host', receipt: { requestId, disposition } } };
}

let snapshotReads = 0;
class FixtureClient extends MockAppClient {
  async snapshot(): Promise<AppSnapshot> {
    document.documentElement.dataset.snapshotReads = String(++snapshotReads);
    return super.snapshot();
  }
}
const client = new FixtureClient(initial, { read, write });

if (fixtureName === 'start') {
  window.addEventListener('flclash:e2e:confirm', () => emit({ kind: 'takeover', takeover: connected.state.takeover }), { once: true });
}

if (receiptFirst) {
  window.addEventListener('flclash:e2e:traffic', () => emit({
    kind: 'traffic', runningRevision: null, traffic: disconnected.state.core.traffic,
  }));
}

if (fixtureName === 'connected') {
  const samples: [number, number][] = [
    [1_800_000, 280_000], [2_300_000, 380_000], [2_100_000, 295_000], [2_900_000, 460_000],
    [3_200_000, 480_000], [2_700_000, 390_000], [3_150_000, 460_000], [3_600_000, 520_000],
  ];
  window.addEventListener('flclash:e2e:traffic', () => {
    for (const [downloadRate, uploadRate] of samples) {
      const sample = parseSnapshot({
        ...connected,
        state: {
          ...connected.state,
          core: {
            ...connected.state.core, traffic: {
              ...connected.state.core.traffic, downloadRate: String(downloadRate), uploadRate: String(uploadRate),
            },
          },
        },
      });
      emit({
        kind: 'traffic',
        runningRevision: sample.state.config.runningRevision,
        traffic: sample.state.core.traffic,
      });
    }
  }, { once: true });
}

const root = document.getElementById('root');
if (!root) throw new Error('Missing FlClashX root');
createRoot(root).render(<App client={client} />);
