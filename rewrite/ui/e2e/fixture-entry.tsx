import { createRoot } from 'react-dom/client';

import scenarios from '../../fixtures/v1/scenarios.json';
import { contractError, parseEvent, parseSnapshot } from '../src/api/bridge';
import type {
  ActiveConfig, AppSnapshot, ApplyReceipt, GroupRef, ImportItem, ImportResult, IntentDisposition, NodeRef, NodeSummary,
  EditorAction, EditorDocumentId, EditorQuery, EditorWriteReply,
  ProfileAction, ProfileDetail, ProfileDraft, ProfileId, ProfileList, ProfileRevision, ProfileSubscriptionSchedule,
  ProfileSubscriptionUsage, ProfileSummary, ProfileWriteReply, ReadReply,
  RecordAction, RecordWriteReply,
  ReadRequest, RecordRow, RuntimeAction, RuntimeDelta, RuntimeState, RuntimeWriteReply, SettingsAction, SettingsState,
  SettingsWriteReply, SnippetAccount, SnippetAuthorization, SnippetBackup, SnippetProvider, TakeoverState, WebDavAccount, WriteReply, WriteRequest,
} from '../src/api/generated';
import { isByteCount, isCloudAccountId, isDurationSeconds, isEditorDocumentId, isFileGrant, isProfileId, isProfileRevision, isRestorePreviewId } from '../src/api/generated.validators';
import { MockAppClient } from '../src/api/mock';
import { wellFormedProfileText } from '../src/profiles/profile-edit';
import { App } from '../src/shell/App';
import '../src/shell/theme.css';

const fixtureName = new URLSearchParams(window.location.search).get('fixture');
const applicationRouting = fixtureName === 'applicationRouting';
const legacyAppearance = fixtureName === 'legacyAppearance';
const receiptFirst = fixtureName === 'receiptFirst' || fixtureName === 'startOverlapsStop'
  || fixtureName === 'failedWithTakeover' || fixtureName === 'queuedStartAtStopReceipt'
  || fixtureName === 'stopAfterSuspend';
const reportsUiErrors = fixtureName === 'uiErrors';
const holdsSettings = fixtureName === 'windowsShortcut' && new URLSearchParams(location.search).has('holdSettings');
let holdSettingsRead = false;
const empty = parseSnapshot(scenarios.noConfiguration);
const connected = parseSnapshot({
  ...scenarios.twoSourceSuccess,
  state: {
    ...scenarios.twoSourceSuccess.state,
    core: {
      ...scenarios.twoSourceSuccess.state.core,
      nodeCount: 5,
      selectedNodes: [
        {
          group: { sourceId: '9007199254740995', name: '自动选择' },
          name: fixtureName === 'longLabels' ? `香港节点${'LongNodeName'.repeat(12)}` : '香港 01',
        },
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
      ...connected.state.config, runningRevision: null, activeSourceIds: [],
      latestApply: applyReceipt({ ...connected.state.config, runningRevision: null, activeSourceIds: [] }, initialRevision(), 'draftOnly'),
    },
  },
};

function withTakeover(takeover: Partial<TakeoverState>): AppSnapshot {
  return { ...connected, state: { ...connected.state, takeover: { ...empty.state.takeover, ...takeover } } };
}

function initialSnapshot(): AppSnapshot {
  switch (fixtureName) {
    case 'empty':
    case 'diagnosticSafe': return empty;
    case 'denied': return parseSnapshot(scenarios.permissionDenied);
    case 'rollback': return parseSnapshot(scenarios.replacementFailed);
    case 'startDeadline':
    case 'processExitUnconfirmed':
    case 'coreExit':
    case 'coreDisconnected': return {
      ...disconnected,
      state: {
        ...disconnected.state,
        phase: { kind: 'failed', error: { ...contractError('network_unavailable', true), field: fixtureName } },
      },
    };
    case 'partialApply': {
      const { config, core } = connected.state;
      const activeSourceIds = config.activeSourceIds.filter((id) => id !== config.primaryProfile);
      const latestApply = {
        ...applyReceipt(config, initialRevision(), 'reload'),
        activeSourceIds,
        issues: [{ ...contractError('validation_failed'), field: 'proxy-groups', profile_id: config.primaryProfile }],
      };
      return {
        ...connected,
        state: {
          ...connected.state,
          config: { ...config, activeSourceIds, latestApply },
          core: { ...core, selectedNodes: core.selectedNodes.filter(({ group }) => activeSourceIds.includes(group.sourceId)) },
        },
      };
    }
    case 'tunNeedsSignedPackage': return {
      ...disconnected,
      capabilities: { ...disconnected.capabilities, tun: false, tunUnavailable: 'signedPackageRequired' },
    };
    case 'tunIntegrationUnavailable': return {
      ...disconnected,
      capabilities: { ...disconnected.capabilities, tun: false, tunUnavailable: 'systemIntegrationUnavailable' },
    };
    case 'portConflict':
    case 'windowsProxyChoice': return {
      ...disconnected,
      capabilities: { ...disconnected.capabilities, systemProxy: true },
    };
    case 'receiptFirst':
    case 'startOverlapsStop':
    case 'queuedStartAtStopReceipt':
    case 'localStart':
    case 'portConflictWithoutAlternative':
    case 'invalidConnectionProfile':
    case 'start':
    case 'permission': return disconnected;
    case 'ambiguous': return connected;
    case 'applicationRouting': return {
      ...connected,
      capabilities: { ...connected.capabilities, desktopAppRoutes: true },
    };
    case 'qrImport': return {
      ...connected,
      capabilities: { ...connected.capabilities, qrImageImport: true },
    };
    case 'profileTransfer': return {
      ...connected,
      capabilities: { ...connected.capabilities, subscriptionLinkCopy: true, subscriptionQrShare: true },
    };
    case 'reconnect':
    case 'longLabels':
    case 'subscriptionUsage':
    case 'profileGroups':
    case 'profileSubRules':
    case 'profileRuleProviders':
    case 'subscriptionSchedule':
    case 'ageImport':
    case 'filePending':
    case 'editorPending':
    case 'editorLarge':
    case 'scriptPreview':
    case 'scriptPending':
    case 'diagnostics':
    case 'uiErrors':
    case 'windowsShortcut':
    case 'stopAfterSuspend':
    case 'legacyAppearance':
    case 'nodeDisplay':
    case 'profileResources':
    case 'snippetAuthorization':
    case 'snippetAuthorizationExpired':
    case 'desktopWindowNoBackground':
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
function initialRevision(): ProfileRevision {
  const revision = connected.state.config.savedRevision;
  if (!revision) throw new Error('Fixture revision is missing');
  return revision;
}

let revisionNumber = BigInt(initialRevision());

function nextRevision(): ProfileRevision {
  const revision = String(++revisionNumber);
  if (!isProfileRevision(revision)) throw new Error('Invalid fixture revision');
  return revision;
}

function profileDetail(id: ProfileId, draft: ProfileDraft, draftRevision: ProfileRevision): ProfileDetail {
  return { draft, issues: [], summary: { id, label: draft.label, format: draft.format, draftRevision } };
}

const profiles = new Map<ProfileId, ProfileDetail>();
let enabledIds: ProfileId[] = [];
if (fixtureName !== 'empty') {
  for (const { sourceId, label } of [
    { sourceId: hongKong.group.sourceId, label: fixtureName === 'longLabels'
      ? `青屿网络${'LongSubscriptionName'.repeat(12)}` : applicationRouting ? '日常网络' : '青屿网络' },
    { sourceId: tokyo.group.sourceId, label: applicationRouting ? '工作网络' : '星河网络' },
  ]) {
    let content = 'mode: rule\n';
    if (fixtureName === 'profileGroups' && sourceId === hongKong.group.sourceId) {
      content = '# keep this comment\nmode: rule\nproxies:\n  - name: QA-Node\n    type: socks5\n    server: 127.0.0.1\n    port: 1080\n'
        + 'proxy-groups:\n  - name: Office\n    type: select\n    hidden: true\n    proxies: [DIRECT]\n'
        + '  - name: Secondary\n    type: select\n    proxies: [Office]\nrules:\n'
        + '  - DOMAIN,existing.test,Secondary # retained rule detail\n  - MATCH,Office\n';
    }
    if (fixtureName === 'profileSubRules' && sourceId === hongKong.group.sourceId) {
      content = '# keep this comment\nmode: rule\nsub-rules:\n  Inner: # keep the comment on the block\n'
        + '    - DST-PORT,41863,REJECT\n  Outer:\n    - SUB-RULE,Inner\nrules:\n  - SUB-RULE,Inner\n  - SUB-RULE,Outer\n  - MATCH,DIRECT\n';
    }
    if (fixtureName === 'profileRuleProviders' && sourceId === hongKong.group.sourceId) {
      content = '# provider draft\nmode: rule\nrule-providers:\n  News:\n    type: inline\n    behavior: domain\n'
        + '    payload:\n      - news.test # retain this item comment\n'
        + '  Feed:\n    type: http\n    behavior: domain\n    url: https://example.test/feed\n    interval: 600\n    header: {User-Agent: [QA fixtures]}\n'
        + 'sub-rules:\n  Secondary:\n    - RULE-SET,News,REJECT\n'
        + 'rules:\n  - AND,((RULE-SET,News),(NETWORK,TCP)),DIRECT\n  - RULE-SET,News,DIRECT\n  - MATCH,REJECT\n'
        + 'dns:\n  nameserver-policy:\n    rule-set:News: [1.1.1.1]\n  fake-ip-filter: [rule-set:News]\n';
    }
    if (fixtureName === 'editorLarge' && sourceId === hongKong.group.sourceId) {
      const line = '# ' + 'x'.repeat(61);
      content = (line + '\n').repeat(65_535) + line + '😃\r\nname: [old]';
    }
    const draft: ProfileDraft = { label, format: 'yaml', content, resources: [] };
    if (fixtureName === 'profileResources' && sourceId === hongKong.group.sourceId) {
      draft.resources.push({ kind: 'ruleProvider', provider: { sourceId, name: '新闻规则' } });
    }
    profiles.set(sourceId, profileDetail(sourceId, draft, initialRevision()));
    enabledIds.push(sourceId);
  }
}

function initialSchedule(): ProfileSubscriptionSchedule {
  const intervalSeconds = '86400';
  if (!isDurationSeconds(intervalSeconds)) throw new Error('Invalid schedule fixture');
  return { id: hongKong.group.sourceId, autoUpdate: true, intervalSeconds };
}

let subscriptionSchedule = initialSchedule();

function profileList(): ProfileList {
  const list = { enabledIds, profiles: Array.from(profiles.values(), ({ summary }) => summary) };
  if (fixtureName === 'subscriptionSchedule' || fixtureName === 'profileTransfer') {
    return { ...list, subscriptionSchedules: [subscriptionSchedule] };
  }
  if (fixtureName !== 'subscriptionUsage') return list;
  const used = '5000000000';
  const total = '10000000000';
  if (!isByteCount(used) || !isByteCount(total)) throw new Error('Invalid quota fixture');
  const expiresAt = String(Date.parse('2026-12-01T00:00:00Z') / 1000) as ProfileSubscriptionUsage['expiresAt'] & string;
  return { ...list, subscriptionUsage: [{
    id: hongKong.group.sourceId, quota: { used, total }, expiresAt,
  }] };
}

function getProfile(id: ProfileId): ProfileDetail {
  const profile = profiles.get(id);
  if (!profile) throw contractError('validation_failed');
  return profile;
}

const editorDocuments = new Map<EditorDocumentId, {
  original: string; text: string; version: number; generations: Map<EditorQuery['kind'], number>;
}>();
let pausedEditorQuery = false;

function writeEditor(requestId: WriteRequest['requestId'], action: EditorAction): EditorWriteReply {
  switch (action.kind) {
    case 'open': {
      const profile = getProfile(action.id);
      if (profile.summary.draftRevision !== action.expected) throw contractError('version_conflict');
      if (!isEditorDocumentId(requestId)) throw contractError('validation_failed');
      const text = profile.draft.content.replace(/\r\n?/g, '\n');
      editorDocuments.set(requestId, { original: text, text, version: 0, generations: new Map() });
      return { kind: 'opened', document: requestId, version: 0 };
    }
    case 'replace': {
      const editor = editorDocuments.get(action.document);
      if (!editor) throw contractError('stale_session');
      if (editor.version !== action.version) throw contractError('version_conflict');
      const splitsPair = (index: number) => /[\uDC00-\uDFFF]/.test(editor.text[index] ?? '');
      if (action.start > action.end || action.end > editor.text.length
        || splitsPair(action.start) || splitsPair(action.end) || wellFormedProfileText(action.text) !== action.text) {
        throw contractError('validation_failed');
      }
      if (action.start !== action.end || action.text) {
        editor.text = editor.text.slice(0, action.start) + action.text + editor.text.slice(action.end);
        editor.version++;
      }
      return { kind: 'replaced', document: action.document, version: editor.version };
    }
    case 'release':
      editorDocuments.delete(action.document);
      document.documentElement.dataset.releasedEditor = action.document;
      return { kind: 'released', document: action.document };
  }
}

function matchingBracket(text: string, offset: number): number | null {
  const open = '([{';
  const close = ')]}';
  const current = text[offset];
  if (!current) return null;
  const start = open.indexOf(current);
  const end = close.indexOf(current);
  const target = start >= 0 ? close[start] : open[end];
  if (!target) return null;
  const step = start >= 0 ? 1 : -1;
  let depth = 1;
  for (let index = offset + step; index >= 0 && index < text.length; index += step) {
    if (text[index] === current) depth++;
    if (text[index] === target && --depth === 0) return index;
  }
  return null;
}

let webDavAccount: WebDavAccount | null = null;
let webDavVersion = 0;
const snippetAccounts: Record<SnippetProvider, SnippetAccount | null> = { github: null, gitee: null };
const remoteSnippets: Record<SnippetProvider, SnippetBackup[]> = { github: [], gitee: [] };
let snippetWrites = 0;
const browserAuthorization = fixtureName === 'snippetAuthorization' || fixtureName === 'snippetAuthorizationExpired';
let pendingSnippetAuthorization: { challenge: SnippetAuthorization; opened: boolean } | undefined;
let settings: SettingsState = {
  appearance: legacyAppearance ? {} : { theme: 'system' },
  applicationRules: {
    defaultRoute: { kind: 'profile' },
    rules: applicationRouting ? [
      { application: { kind: 'desktopProgram', applicationId: 'Safari' }, route: { kind: 'profile' } },
      { application: { kind: 'desktopProgram', applicationId: '企业微信' }, route: { kind: 'direct' } },
      {
        application: { kind: 'desktopProgram', applicationId: 'Telegram' },
        route: { kind: 'group', target: { kind: 'manual', candidate: {
          group: { sourceId: tokyo.group.sourceId, name: '通讯组' }, nodeNameFilter: null,
        } }, fallback: 'reject' },
      },
    ] : [],
  },
  desktop: {
    autoConnect: false,
    ...(fixtureName === 'desktopWindowNoBackground' ? {} : { runInBackground: true, silentStart: false }),
  },
  ...(fixtureName === 'desktopWindowNoBackground' ? {} : { loginLaunchStatus: { kind: 'disabled' } }),
  network: {
    subscriptionUserAgent: { kind: 'default' }, subscriptionCheckCertificate: true,
    systemProxy: initial.state.takeover.systemProxy === 'on', tun: initial.state.takeover.tun === 'on',
  },
  resources: { autoUpdate: false },
  revision: initialRevision(),
};
let pendingReconnect: ApplyReceipt | null = null;

const groups: { group: GroupRef; nodes: NodeSummary[] }[] = [
  {
    group: hongKong.group,
    nodes: [
      { node: hongKong, delayMs: fixtureName === 'nodeDisplay' ? 310 : 32 },
      { node: { ...hongKong, name: '香港 02' }, delayMs: 180 },
      { node: { ...hongKong, name: '香港 03' }, delayMs: fixtureName === 'nodeDisplay' ? 90 : 360 },
      { node: { ...hongKong, name: '香港 04' }, delayMs: 0 },
    ],
  },
  { group: tokyo.group, nodes: [{ node: tokyo, delayMs: 71 }] },
];

function sameGroup(left: GroupRef, right: GroupRef): boolean {
  return left.sourceId === right.sourceId && left.name === right.name;
}

function sameNode(left: NodeRef, right: NodeRef): boolean {
  return left.name === right.name && sameGroup(left.group, right.group);
}

const hasRecords = fixtureName === 'connected' || fixtureName === 'reconnect' || fixtureName === 'diagnostics'
  || reportsUiErrors || applicationRouting;
const observedAt = '2026-11-30T02:38:00Z';
const records: RecordRow[] = hasRecords ? [
  ...[
    { id: 'github', destination: 'github.com', node: hongKong },
    { id: 'apple', destination: 'apple.com', node: tokyo },
    { id: 'wikipedia', destination: 'wikipedia.org', node: { group: hongKong.group, name: 'DIRECT' } },
  ].map((row): RecordRow => ({
    ...row, kind: 'connection', active: fixtureName === 'diagnostics' && row.id === 'github',
    applicationId: applicationRouting ? row.id === 'github' ? 'Notes.exe' : 'Safari' : null,
    downloaded: zero, uploaded: zero, observedAt,
    ...(fixtureName === 'diagnostics' && row.id === 'github' ? {
      node: null, chains: [{ name: '东京中转' }, { name: '开发工具' }], rule: 'Domain', rulePayload: 'github.com',
    } : {}),
  })),
  { kind: 'log', id: 'log-ready', observedAt, level: 'info', redactedMessage: '内核已就绪' },
  { kind: 'dns', id: 'dns-app', observedAt, domain: 'example.test', initiator: null, answers: ['192.0.2.4'] },
  { kind: 'dns', id: 'dns-missing', observedAt, domain: 'missing.fixture.test', initiator: null,
    answers: [], upstream: 'udp://192.0.2.53:53', ttlSeconds: 8 },
] : [];

async function read(request: ReadRequest): Promise<ReadReply> {
  switch (request.kind) {
    case 'runtime': {
      const state = await client.readState();
      return {
        kind: 'runtime',
        detail: {
          state,
          ...(state.takeover.localListener === 'on' ? { localProxy: `127.0.0.1:${temporaryPort ?? 17950}` } : {}),
          groups: groups
            .filter(({ group }) => state.config.activeSourceIds.includes(group.sourceId))
            .map(({ group, nodes }) => ({
              group,
              nodes,
              selected: state.core.selectedNodes.find((node) => sameGroup(node.group, group)) ?? null,
            })),
        },
      };
    }
    case 'profiles': {
      if (fixtureName === 'diagnosticSafe') throw { ...contractError('unsupported_config'), field: 'diagnosticMode' };
      const { query } = request;
      if (query.kind === 'list') return { kind: 'profiles', reply: { kind: 'list', list: profileList() } };
      const detail = getProfile(query.id);
      if (query.kind === 'detail') return { kind: 'profiles', reply: { kind: 'detail', detail } };
      if (query.kind === 'resources') return { kind: 'profiles', reply: { kind: 'resources', resources: {
        id: query.id, files: detail.draft.resources,
        ...(detail.savedScriptRevision && { savedScriptRevision: detail.savedScriptRevision }),
      } } };
      if (query.revision !== detail.summary.draftRevision) throw contractError('version_conflict', true);
      return {
        kind: 'profiles',
        reply: {
          kind: 'preview',
          preview: { id: query.id, revision: query.revision, issues: [], redactedYaml: 'mode: rule\n' },
        },
      };
    }
    case 'editor': {
      const { query } = request;
      const { document: handle, version, generation } = query;
      const editor = editorDocuments.get(handle);
      if (!editor) throw contractError('stale_session');
      if (version !== editor.version) throw contractError('version_conflict');
      if (generation <= (editor.generations.get(query.kind) ?? 0)) throw contractError('stale_session');
      editor.generations.set(query.kind, generation);
      const text = editor.text;
      if (fixtureName === 'editorPending' && !pausedEditorQuery) {
        pausedEditorQuery = true;
        document.documentElement.dataset.pendingEditor = handle;
        await new Promise<void>((resolve) => {
          window.addEventListener('flclash:e2e:editor', () => resolve(), { once: true });
        });
        document.documentElement.dataset.returnedEditor = handle;
      }
      const stamp = { document: handle, version, generation };
      if (query.kind === 'matchingBracket') {
        return { kind: 'editor', reply: { kind: query.kind, ...stamp, offset: matchingBracket(text, query.offset) } };
      }
      if (query.kind === 'wordCompletions') {
        const words = [...new Set(text.match(/[A-Za-z_][A-Za-z0-9_]*/g) ?? [])]
          .filter((word) => word.startsWith(query.prefix)).sort();
        return { kind: 'editor', reply: { kind: query.kind, ...stamp, words } };
      }
      if (query.kind === 'folds' || query.kind === 'guides') {
        const lines = text.split('\n');
        const folds = lines.slice(query.firstLine, query.firstLine + query.lineCount).flatMap((line, offset) => {
          if (!line.trimEnd().endsWith(':')) return [];
          const indent = line.length - line.trimStart().length;
          const startLine = query.firstLine + offset;
          let endLine = startLine;
          for (const next of lines.slice(startLine + 1)) {
            if (next.length - next.trimStart().length <= indent) break;
            endLine++;
          }
          return endLine === startLine ? [] : [{ startLine, endLine, indent }];
        });
        if (query.kind === 'guides') {
          const guides = folds.map(({ startLine, endLine, indent }) => ({
            startLine, endLine: endLine + 1, indentLevel: Math.floor(indent / Math.max(query.tabSize, 1)), leadingSpaces: indent,
          }));
          return { kind: 'editor', reply: { kind: query.kind, ...stamp, guides } };
        }
        return { kind: 'editor', reply: { kind: query.kind, ...stamp,
          folds: folds.map(({ startLine, endLine }) => ({ startLine, endLine })),
        } };
      }
      const same = text.slice(0, query.start) + query.text + text.slice(query.end) === editor.original;
      return { kind: 'editor', reply: { kind: query.kind, ...stamp, same } };
    }
    case 'records': {
      const { query } = request;
      if (query.kind === 'detail') {
        const row = records.find(({ id }) => id === query.id);
        if (!row) throw contractError('validation_failed');
        return { kind: 'records', reply: {
          kind: 'detail', row, ...(fixtureName === 'diagnostics' && row.id === 'github' ? { network: 'udp' } : {}),
        } };
      }
      const { feed, limit, filters, includeRuleOptions } = query.query;
      const feedRows = records.filter((row) => {
        if (feed === 'active') return row.kind === 'connection' && row.active;
        return row.kind === ({ recent: 'connection', dns: 'dns', logs: 'log' } as const)[feed];
      });
      const ruleLabel = (row: RecordRow) => row.kind === 'connection' && row.rule
        ? (row.rulePayload ? `${row.rule}(${row.rulePayload})` : row.rule)
        : '';
      const rows = feedRows.filter((row) => {
        const text = row.kind === 'log' ? row.redactedMessage : row.kind === 'connection' ? row.destination : row.domain;
        if (filters.search && !text.toLocaleLowerCase().includes(filters.search.toLocaleLowerCase())) return false;
        if (filters.outbound && (row.kind !== 'connection' || row.chains?.[0]?.name !== filters.outbound)) return false;
        if (filters.network && (row.kind !== 'connection' || (row.id === 'github' ? 'udp' : 'tcp') !== filters.network)) return false;
        if (filters.applicationId && (row.kind !== 'connection' || row.applicationId !== filters.applicationId)) return false;
        return !filters.rules?.length || filters.rules.includes(ruleLabel(row));
      }).slice(0, limit);
      const ruleOptions = includeRuleOptions ? [...new Set(feedRows.map(ruleLabel).filter(Boolean))].sort() : undefined;
      return { kind: 'records', reply: {
        kind: 'page', page: { completeness: 'complete', cursor: null, rows, ...(ruleOptions && { ruleOptions }) },
      } };
    }
    case 'settings': {
      if (request.query.kind === 'webDav') return { kind: 'webDav', account: webDavAccount };
      if (request.query.kind === 'snippetAccount') {
        const { provider } = request.query;
        return { kind: 'snippetAccount', provider, account: snippetAccounts[provider], browserAuthorization };
      }
      if (request.query.kind === 'applicationGroups') {
        return { kind: 'applicationGroups', groups: enabledIds.map((sourceId) => ({ sourceId, name: '通讯组' })) };
      }
      if (fixtureName !== 'windowsShortcut') return { kind: 'settings', settings };
      if (holdSettingsRead) {
        holdSettingsRead = false;
        document.documentElement.dataset.settingsRead = 'pending';
        await new Promise<void>((resolve) => window.addEventListener('flclash:e2e:settings-read', () => resolve(), { once: true }));
      }
      const savedShortcut = sessionStorage.getItem('fixture.connectionShortcut');
      return {
        kind: 'settings',
        settings: {
          ...settings,
          desktop: { ...settings.desktop, toggleConnectionShortcut: savedShortcut ?? 'Ctrl+Shift+F8' },
          connectionShortcutStatus: savedShortcut === null ? {
            kind: 'unavailable',
            error: { ...contractError('permission_denied'), field: 'toggleConnectionShortcut' },
          } : savedShortcut ? { kind: 'registered' } : { kind: 'disabled' },
        },
      };
    }
  }
}

let cursor = initial.cursor;
let latestRequest: WriteRequest['requestId'] | undefined;
let hostSnapshotAheadOfEvents: AppSnapshot | undefined;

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
  const config = fixtureName === 'partialApply'
    ? { ...disconnected.state.config, latestApply: initial.state.config.latestApply }
    : disconnected.state.config;
  emit({ kind: 'applied', core: disconnected.state.core, config });
  emit({ kind: 'phase', phase: { kind: 'stopped' } });
}

let temporaryPort: number | undefined;

async function writeConnection(requestId: WriteRequest['requestId'], running: boolean, port?: number): Promise<RuntimeWriteReply> {
  if (running && fixtureName === 'invalidConnectionProfile') {
    const error = { ...contractError('validation_failed'), field: 'proxy-groups', profile_id: disconnected.state.config.primaryProfile };
    emit({ kind: 'phase', phase: { kind: 'failed', error } });
    throw error;
  }
  if (running && !port && (fixtureName === 'portConflict' || fixtureName === 'portConflictWithoutAlternative')) {
    throw { ...contractError('port_in_use', true), field: 'mixedPort',
      port_conflict: { port: 7890, suggestedPort: fixtureName === 'portConflict' ? 7891 : null } };
  }
  temporaryPort = port;
  latestRequest = requestId;
  let disposition: IntentDisposition = 'applied';

  if (receiptFirst) {
    if (fixtureName === 'startOverlapsStop' && !running) {
      started();
      emit({ kind: 'takeover', takeover: connected.state.takeover });
    }
    if (fixtureName === 'queuedStartAtStopReceipt' && !running) {
      hostSnapshotAheadOfEvents = parseSnapshot({
        ...connected,
        cursor: { ...cursor, sequence: String(BigInt(cursor.sequence) + 3n) },
      });
      window.addEventListener('flclash:e2e:deliver-start', () => {
        started();
        emit({ kind: 'takeover', takeover: connected.state.takeover });
        hostSnapshotAheadOfEvents = undefined;
      }, { once: true });
    }
    if (fixtureName === 'stopAfterSuspend' && !running) disposition = 'coalesced';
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
  } else if (!running) {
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
    if (fixtureName === 'localStart' || fixtureName === 'startDeadline' || fixtureName === 'coreExit' || fixtureName === 'windowsProxyChoice' || port) {
      emit({ kind: 'takeover', takeover: withTakeover({ localListener: 'on' }).state.takeover });
    }
  }
  return { kind: 'host', receipt: { requestId, disposition } };
}

async function writeRuntime(
  requestId: WriteRequest['requestId'],
  action: RuntimeAction,
): Promise<RuntimeWriteReply> {
  if (action.kind === 'setConnection') return writeConnection(requestId, action.running);
  if (action.kind === 'startWithSystemProxy') {
    const receipt = await writeConnection(requestId, true);
    emit({ kind: 'takeover', takeover: withTakeover({ localListener: 'on', systemProxy: 'on' }).state.takeover });
    return receipt;
  }
  if (action.kind === 'retryWithPort') {
    const receipt = await writeConnection(requestId, true, action.port);
    if (action.systemProxy) {
      emit({ kind: 'takeover', takeover: withTakeover({ localListener: 'on', systemProxy: 'on' }).state.takeover });
    }
    document.documentElement.dataset.runtimeCommand = `${action.kind}:${action.port}:${action.systemProxy}`;
    return receipt;
  }
  const { dataset } = document.documentElement;
  dataset.runtimeCommand = action.kind;
  const { core, config } = await client.readState();
  if (core.status !== 'ready') throw contractError('unsupported_config');

  switch (action.kind) {
    case 'setMode':
      dataset.runtimeTarget = action.mode;
      delete dataset.runtimeSource;
      emit({ kind: 'applied', config, core: { ...core, mode: action.mode } });
      return { kind: 'core', reply: { kind: 'modeSet', mode: action.mode } };
    case 'selectNode': {
      const { node } = action;
      dataset.runtimeSource = node.group.sourceId;
      dataset.runtimeTarget = node.name;
      const group = groups.find((entry) => sameGroup(entry.group, node.group));
      if (!config.activeSourceIds.includes(node.group.sourceId)
        || !group?.nodes.some((sample) => sameNode(sample.node, node))) {
        throw contractError('validation_failed');
      }
      const selectedNodes = core.selectedNodes.filter((selected) => !sameGroup(selected.group, node.group));
      emit({ kind: 'applied', config, core: { ...core, selectedNodes: [...selectedNodes, node] } });
      return { kind: 'core', reply: { kind: 'nodeSelected', node } };
    }
    case 'testDelay': {
      const { target } = action;
      const groupRef = target.kind === 'group' ? target.group : target.node.group;
      dataset.runtimeSource = groupRef.sourceId;
      dataset.runtimeTarget = target.kind === 'group' ? target.group.name : target.node.name;
      const group = groups.find(({ group }) => sameGroup(group, groupRef));
      if (!group || !config.activeSourceIds.includes(groupRef.sourceId)) throw contractError('validation_failed');
      await new Promise<void>((resolve) => window.setTimeout(resolve, 300));
      if (reportsUiErrors) throw contractError('network_unavailable', true);
      const delays = sameGroup(groupRef, hongKong.group) ? [24, 160, 340, 0] : [63];
      group.nodes = group.nodes.map((sample, index) => (
        target.kind === 'group' || sameNode(sample.node, target.node)
          ? { ...sample, delayMs: delays[index] ?? null }
          : sample
      ));
      const samples = target.kind === 'group' ? group.nodes : group.nodes.filter(({ node }) => sameNode(node, target.node));
      if (!samples.length) throw contractError('validation_failed');
      return { kind: 'core', reply: { kind: 'delay', target, samples } };
    }
  }
}

let profileNumber = BigInt(hongKong.group.sourceId);

function importProfile(item: ImportItem): ImportResult {
  if (item.kind === 'file') return { kind: 'failed', error: contractError('unsupported_config') };
  const draft: ProfileDraft = { label: '测试配置', format: 'yaml', content: 'mode: rule\n', resources: [] };
  if (item.kind === 'url') {
    try {
      const url = new URL(item.url);
      if (url.protocol !== 'https:' && url.protocol !== 'http:') {
        return { kind: 'failed', error: contractError('validation_failed') };
      }
      draft.label = url.hostname;
    } catch {
      return { kind: 'failed', error: contractError('validation_failed') };
    }
  } else if (item.kind === 'text') {
    if (item.content.trim() === '') return { kind: 'failed', error: contractError('validation_failed') };
    draft.content = item.content;
  }
  const id = String(++profileNumber);
  if (!isProfileId(id)) throw new Error('Invalid fixture profile ID');
  const profile = profileDetail(id, item.kind === 'draft' ? item.draft : draft, nextRevision());
  profiles.set(id, profile);
  return { kind: 'imported', profile: profile.summary };
}

function publishApply(
  { config, core }: RuntimeState,
  receipt: ApplyReceipt,
  primaryProfile = config.primaryProfile,
) {
  const selectedNodes = core.selectedNodes.filter(({ group }) => receipt.activeSourceIds.includes(group.sourceId));
  const applied: ActiveConfig = {
    activeSourceIds: receipt.activeSourceIds,
    latestApply: receipt,
    primaryProfile,
    runningRevision: receipt.runningRevision,
    savedRevision: receipt.savedRevision,
  };
  emit({ kind: 'applied', config: applied, core: { ...core, selectedNodes } });
}

function applyReceipt(
  config: ActiveConfig,
  savedRevision: ProfileRevision,
  effect: ApplyReceipt['effect'],
): ApplyReceipt {
  return {
    activeSourceIds: config.activeSourceIds,
    savedRevision,
    runningRevision: config.runningRevision,
    issues: [],
    effect,
  };
}

async function writeProfiles(action: ProfileAction): Promise<ProfileWriteReply> {
  const { dataset } = document.documentElement;
  dataset.profileCommand = action.kind;
  delete dataset.profileTarget;

  switch (action.kind) {
    case 'import':
      return { kind: 'import', results: action.items.map(importProfile) };
    case 'importLocalProxy': {
      const endpoint = URL.parse(action.address.includes('://') ? action.address : `http://${action.address}`);
      if (!endpoint || !['http:', 'https:', 'socks5:'].includes(endpoint.protocol)
        || (endpoint.pathname && endpoint.pathname !== '/')) {
        return { kind: 'import', results: [{ kind: 'failed', error: { ...contractError('validation_failed'), field: 'address' } }] };
      }
      return { kind: 'import', results: [importProfile({
        kind: 'draft', draft: { label: action.label, format: 'yaml', content: 'mode: rule\n', resources: [] },
      })] };
    }
    case 'refresh': {
      dataset.profileTarget = action.ids[0] ?? '';
      const requested = action.ids.map(getProfile);
      if (fixtureName === 'subscriptionUsage' && !dataset.subscriptionUsageExpired) {
        dataset.subscriptionUsageExpired = 'true';
        return {
          kind: 'refresh', profiles: [],
          issues: requested.map(({ summary }) => ({
            ...contractError('validation_failed'), profile_id: summary.id, field: 'expire',
          })),
        };
      }
      if (reportsUiErrors || fixtureName === 'subscriptionUsage') return {
        kind: 'refresh',
        issues: action.ids.map((profile_id) => ({ ...contractError('network_unavailable', true), profile_id })),
        profiles: [],
      };
      const refreshed = requested.map((profile): ProfileSummary => {
        const { summary, draft } = profile;
        const detail = { ...profile, ...profileDetail(summary.id, draft, nextRevision()) };
        profiles.set(summary.id, detail);
        return detail.summary;
      });
      return { kind: 'refresh', issues: [], profiles: refreshed };
    }
    case 'saveDraft': {
      dataset.profileTarget = action.id;
      const profile = getProfile(action.id);
      if (profile.summary.draftRevision !== action.expected) throw contractError('version_conflict', true);
      const updated = { ...profile, ...profileDetail(action.id, action.draft, nextRevision()) };
      profiles.set(action.id, updated);
      return { kind: 'saveDraft', profile: updated.summary };
    }
    case 'saveSubscriptionSchedule': {
      const { expected, autoUpdate, intervalSeconds } = action;
      if (fixtureName !== 'subscriptionSchedule' || expected.id !== subscriptionSchedule.id) {
        throw contractError('unsupported_config');
      }
      if (expected.autoUpdate !== subscriptionSchedule.autoUpdate || expected.intervalSeconds !== subscriptionSchedule.intervalSeconds) {
        throw { ...contractError('version_conflict'), field: 'subscriptionSchedule' };
      }
      subscriptionSchedule = { ...expected, autoUpdate, intervalSeconds: intervalSeconds ?? expected.intervalSeconds };
      return { kind: 'saveSubscriptionSchedule', schedule: subscriptionSchedule };
    }
    case 'repairSubscription': {
      const detail = getProfile(action.id);
      if (action.expected !== detail.summary.draftRevision) throw contractError('version_conflict', true);
      if (action.identity?.kind === 'paste' && action.identity.value !== 'AGE-SECRET-KEY-ACCEPTED') {
        throw { ...contractError('permission_denied'), field: 'ageCredential' };
      }
      if (!action.url && !action.identity) throw contractError('validation_failed');
      dataset.repairedSubscription = action.id;
      return { kind: 'repairSubscription', profile: detail.summary };
    }
    case 'saveRuleProviderFile': throw contractError('permission_denied');
    case 'saveScript': {
      if (scriptGrants.get(action.grant) !== action.id) {
        throw { ...contractError('validation_failed'), field: 'scriptFile' };
      }
      scriptGrants.delete(action.grant);
      const profile = getProfile(action.id);
      if (profile.summary.draftRevision !== action.expected || profile.savedScriptRevision !== action.scriptRevision) {
        throw contractError('version_conflict');
      }
      const scriptRevision = nextRevision();
      profiles.set(action.id, { ...profile, savedScriptRevision: scriptRevision });
      return { kind: 'saveScript', id: action.id, expected: action.expected, scriptRevision };
    }
    case 'previewScript':
    case 'previewSavedScript': {
      const profile = getProfile(action.id);
      if (action.kind === 'previewScript') {
        if (scriptGrants.get(action.grant) !== null) throw { ...contractError('validation_failed'), field: 'scriptFile' };
        scriptGrants.delete(action.grant);
      }
      if (action.kind === 'previewSavedScript' && profile.savedScriptRevision !== action.scriptRevision) {
        throw { ...contractError('version_conflict'), field: 'scriptRevision' };
      }
      if (profile.summary.draftRevision !== action.expected) throw contractError('version_conflict');
      if (fixtureName === 'scriptPending') {
        dataset.scriptPreview = 'pending';
        await new Promise<void>((resolve) => window.addEventListener('flclash:e2e:script', () => resolve(), { once: true }));
        dataset.scriptPreview = 'complete';
      }
      if (action.content.includes('bad input')) {
        throw { ...contractError('validation_failed'), field: 'scriptOutput' };
      }
      const preview = { id: action.id, expected: action.expected, content: action.content.replace('mode: rule', 'mode: direct') };
      return action.kind === 'previewScript' ? { kind: 'previewScript', ...preview }
        : { kind: 'previewSavedScript', ...preview, scriptRevision: action.scriptRevision };
    }
    case 'setEnabled': {
      dataset.profileTarget = action.ids[0] ?? '';
      if (new Set(action.ids).size !== action.ids.length || action.ids.some((id) => !profiles.has(id))) {
        throw contractError('validation_failed');
      }
      enabledIds = action.ids;
      const { config, core } = await client.readState();
      emit({ kind: 'applied', config: { ...config, savedRevision: nextRevision() }, core });
      return { kind: 'setEnabled', list: profileList() };
    }
    case 'reorder': {
      if (profiles.size !== action.expected.length
        || [...profiles.keys()].some((id, index) => action.expected[index] !== id)) {
        throw contractError('version_conflict', true);
      }
      if (new Set(action.ids).size !== profiles.size || action.ids.length !== profiles.size
        || action.ids.some((id) => !profiles.has(id))) throw contractError('validation_failed');
      const ordered = action.ids.map((id) => [id, getProfile(id)] as const);
      profiles.clear();
      for (const [id, profile] of ordered) profiles.set(id, profile);
      return { kind: 'reorder', list: profileList() };
    }
    case 'delete': {
      if (getProfile(action.id).summary.draftRevision !== action.expected) throw contractError('version_conflict', true);
      profiles.delete(action.id);
      enabledIds = enabledIds.filter((id) => id !== action.id);
      return { kind: 'delete', id: action.id, list: profileList() };
    }
    case 'apply': {
      const state = await client.readState();
      const { config } = state;
      if (action.revision !== config.savedRevision || action.expected !== (config.runningRevision ?? config.savedRevision)) {
        throw contractError('version_conflict', true);
      }
      if (state.core.status === 'ready' && !applicationRouting) throw contractError('unsupported_config');
      if (!enabledIds.length) throw contractError('validation_failed');
      const receipt = applyReceipt(config, action.revision, 'draftOnly');
      if (applicationRouting && state.core.status === 'ready') {
        receipt.effect = 'reload';
        receipt.runningRevision = action.revision;
        receipt.activeSourceIds = [...enabledIds];
      }
      publishApply(state, receipt, enabledIds[0] ?? null);
      return { kind: 'apply', receipt };
    }
  }
}

const scriptGrants = new Map<string, ProfileId | null>();

function publishNetwork(state: RuntimeState, receipt: ApplyReceipt) {
  const { takeover } = state;
  emit({
    kind: 'takeover',
    takeover: {
      ...takeover,
      systemProxy: takeover.systemProxy === 'unsupported' ? 'unsupported' : settings.network.systemProxy ? 'on' : 'off',
      tun: takeover.tun === 'unsupported' ? 'unsupported' : settings.network.tun ? 'on' : 'off',
    },
  });
  publishApply(state, receipt);
}

async function writeSettings(action: SettingsAction): Promise<SettingsWriteReply> {
  document.documentElement.dataset.settingsCommand = action.kind;
  if (action.kind === 'setLaunchAtLogin') {
    if (!settings.loginLaunchStatus) throw contractError('unsupported_config');
    const status: NonNullable<SettingsState['loginLaunchStatus']> = {
      kind: action.enabled ? 'registered' : 'disabled',
    };
    settings = { ...settings, loginLaunchStatus: status };
    return { kind: 'setLaunchAtLogin', status };
  }
  const state = await client.readState();
  if (action.kind === 'confirmReconnect') {
    if (!pendingReconnect || pendingReconnect.savedRevision !== action.revision) {
      throw contractError('version_conflict', true);
    }
    const receipt: ApplyReceipt = { ...pendingReconnect, effect: 'reload', runningRevision: action.revision };
    pendingReconnect = null;
    publishNetwork(state, receipt);
    return { kind: 'confirmReconnect', receipt };
  }
  const { patch } = action;
  const shortcut = patch.desktop?.toggleConnectionShortcut;
  if (holdsSettings) {
    document.documentElement.dataset.settingsSave = typeof shortcut === 'string' ? 'shortcut' : 'userAgent';
    await new Promise<void>((resolve) => window.addEventListener('flclash:e2e:settings', () => resolve(), { once: true }));
  }
  if (reportsUiErrors || action.expected !== settings.revision) {
    if (holdsSettings) document.documentElement.dataset.settingsSave = 'conflict';
    throw contractError('version_conflict', true);
  }
  if (applicationRouting && patch.applicationRules?.rules.some(({ application }) =>
    application.kind === 'desktopProgram' && application.applicationId === 'blocked.exe')) {
    throw contractError('permission_denied');
  }
  if (holdsSettings && shortcut === 'Ctrl+Shift+F8') {
    throw { ...contractError('permission_denied'), field: 'toggleConnectionShortcut' };
  }
  if (fixtureName === 'windowsShortcut' && typeof shortcut === 'string') {
    sessionStorage.setItem('fixture.connectionShortcut', shortcut);
  }
  const writesNetwork = typeof patch.network?.tun === 'boolean' || typeof patch.network?.systemProxy === 'boolean';
  const revision = nextRevision();
  settings = {
    ...settings,
    revision,
    appearance: { ...settings.appearance, ...patch.appearance },
    applicationRules: patch.applicationRules ?? settings.applicationRules,
    desktop: { ...settings.desktop, ...patch.desktop },
    network: { ...settings.network, ...patch.network },
    resources: { ...settings.resources, ...patch.resources },
  };
  const receipt = applyReceipt(state.config, revision, 'liveUpdate');
  if (holdsSettings) {
    holdSettingsRead = shortcut === 'Ctrl+Shift+F9';
    document.documentElement.dataset.settingsSave = 'saved';
  }
  if (patch.applicationRules || patch.network?.overrides) {
    receipt.effect = 'draftOnly';
    emit({ kind: 'applied', config: { ...state.config, savedRevision: nextRevision() }, core: state.core });
    return { kind: 'save', receipt };
  }
  if (!writesNetwork) return { kind: 'save', receipt };
  if (state.core.status !== 'ready') {
    receipt.effect = 'draftOnly';
  } else if (fixtureName === 'reconnect' && (
    (typeof patch.network?.tun === 'boolean' && patch.network.tun !== (state.takeover.tun === 'on'))
    || (typeof patch.network?.systemProxy === 'boolean' && patch.network.systemProxy !== (state.takeover.systemProxy === 'on'))
  )) {
    receipt.effect = 'reconnectRequired';
    pendingReconnect = receipt;
    publishApply(state, receipt);
  } else {
    pendingReconnect = null;
    receipt.runningRevision = revision;
    publishNetwork(state, receipt);
  }
  return { kind: 'save', receipt };
}

async function write({ requestId, action }: WriteRequest): Promise<WriteReply> {
  switch (action.kind) {
    case 'backup': {
      const cloud = action.action;
      if (cloud.kind === 'beginSnippetAuthorization') {
        if (!browserAuthorization) throw contractError('unsupported_config');
        const challenge = { id: requestId, provider: cloud.provider, retryAfterMs: 100,
          userCode: cloud.provider === 'github' ? 'TEST-1234' : '' };
        pendingSnippetAuthorization = { challenge, opened: false };
        return { kind: 'backup', reply: { kind: 'snippetAuthorization', challenge } };
      }
      if (cloud.kind === 'openSnippetAuthorization' || cloud.kind === 'pollSnippetAuthorization'
        || cloud.kind === 'cancelSnippetAuthorization') {
        const pending = pendingSnippetAuthorization;
        const ack = { kind: 'backup', reply: { kind: 'snippetAuthorizationAck', authorization: cloud.authorization } } satisfies WriteReply;
        if (cloud.kind === 'cancelSnippetAuthorization') {
          if (pending?.challenge.id === cloud.authorization) pendingSnippetAuthorization = undefined;
          document.documentElement.dataset.snippetAuthorizationCancelled = '1';
          return ack;
        }
        if (pending?.challenge.id !== cloud.authorization) throw contractError('stale_session');
        if (cloud.kind === 'openSnippetAuthorization') {
          pending.opened = true;
          return ack;
        }
        if (!pending.opened) return { kind: 'backup', reply: { kind: 'snippetAuthorization', challenge: { ...pending.challenge } } };
        if (fixtureName === 'snippetAuthorizationExpired') {
          throw { ...contractError('permission_denied'), field: 'snippetAuthorizationExpired' };
        }
        const id = String(requestId);
        if (!isCloudAccountId(id)) throw contractError('validation_failed');
        const account = { id, provider: cloud.provider, login: 'browser-fixture-account' };
        snippetAccounts[cloud.provider] = account;
        pendingSnippetAuthorization = undefined;
        return { kind: 'backup', reply: { kind: 'snippetAccount', provider: cloud.provider, account } };
      }
      if (cloud.kind === 'connectSnippet') {
        const id = String(requestId);
        if (!isCloudAccountId(id) || cloud.token !== 'test-provider-token') {
          throw { ...contractError('permission_denied'), field: 'snippetAuthentication' };
        }
        if (cloud.expected !== (snippetAccounts[cloud.provider]?.id ?? null)) throw contractError('version_conflict');
        const account = { id, provider: cloud.provider, login: 'fixture-account' };
        snippetAccounts[cloud.provider] = account;
        return { kind: 'backup', reply: { kind: 'snippetAccount', provider: cloud.provider, account } };
      }
      if (cloud.kind === 'disconnectSnippet') {
        if (cloud.account !== snippetAccounts[cloud.provider]?.id) throw contractError('version_conflict');
        snippetAccounts[cloud.provider] = null;
        return { kind: 'backup', reply: { kind: 'snippetAccount', provider: cloud.provider, account: null } };
      }
      if (cloud.kind === 'listSnippets' || cloud.kind === 'uploadSnippet' || cloud.kind === 'previewSnippet') {
        const snippetAccount = Object.values(snippetAccounts).find((value) => value?.id === cloud.account);
        if (!snippetAccount) throw contractError('version_conflict');
        const backups = remoteSnippets[snippetAccount.provider];
        if (cloud.kind === 'listSnippets') return {
          kind: 'backup', reply: { kind: 'snippets', account: cloud.account, backups },
        };
        if (cloud.password !== 'fixture backup password') {
          throw { ...contractError('validation_failed'), field: 'snippetDecryption' };
        }
        const target = cloud.kind === 'uploadSnippet' ? cloud.target : cloud.backup;
        if (target && !backups.some(({ id, updatedAt }) => target.id === id && target.updatedAt === updatedAt)) {
          throw { ...contractError('version_conflict'), field: 'snippetBackupChanged' };
        }
        if (cloud.kind === 'uploadSnippet') {
          ++snippetWrites;
          const backup = { id: target?.id ?? `archive${snippetWrites}`,
            updatedAt: new Date(Date.UTC(2026, 0, 1, 0, 0, snippetWrites)).toISOString() };
          remoteSnippets[snippetAccount.provider] = [backup, ...backups.filter(({ id }) => backup.id !== id)];
          document.documentElement.dataset.snippetWrites = String(snippetWrites);
          if (cloud.merge && target) document.documentElement.dataset.snippetMerged = target.id;
          return { kind: 'backup', reply: { kind: 'snippetUploaded', receipt: {
            account: cloud.account, backup, writtenProfiles: profiles.size, issues: [],
          } } };
        }
      }
      if (action.action.kind === 'saveWebDav') {
        const { input } = action.action;
        if ((input.expected ?? null) !== (webDavAccount?.id ?? null)) {
          throw contractError('version_conflict');
        }
        const id = String(requestId);
        if (!isCloudAccountId(id)) throw contractError('validation_failed');
        webDavAccount = { id, baseUrl: input.baseUrl, fileName: input.fileName, username: input.username,
          hasPassword: input.password == null ? webDavAccount?.hasPassword ?? false : !!input.password };
        return { kind: 'backup', reply: { kind: 'webDavAccount', account: webDavAccount } };
      }
      if (action.action.kind === 'removeWebDav') {
        if (action.action.account !== webDavAccount?.id) throw contractError('version_conflict');
        webDavAccount = null;
        return { kind: 'backup', reply: { kind: 'webDavAccount', account: null } };
      }
      if (action.action.kind === 'inspectWebDav') {
        if (action.action.account !== webDavAccount?.id) throw contractError('version_conflict');
        const file = webDavVersion ? { etag: `"${webDavVersion}"` } : null;
        return { kind: 'backup', reply: { kind: 'webDavStatus', account: action.action.account, file } };
      }
      if (action.action.kind === 'export' && action.action.destination.kind === 'cloudAccount') {
        if (action.action.destination.accountId !== webDavAccount?.id) throw contractError('version_conflict');
        if ((action.action.expectedEtag ?? null) !== (webDavVersion ? `"${webDavVersion}"` : null)) {
          throw { ...contractError('version_conflict'), field: 'webDavBackupChanged' };
        }
        document.documentElement.dataset.webDavUploads = String(++webDavVersion);
        return { kind: 'backup', reply: { kind: 'export', receipt: {
          writtenProfiles: profiles.size, destination: action.action.destination,
        } } };
      }
      if (action.action.kind === 'exportLocal') {
        const options = new URLSearchParams(location.search);
        if (options.has('cancelBackup')) {
          return { kind: 'backup', reply: { kind: 'exportCancelled' } };
        }
        const grant = '3a13cc57-91c5-4fc3-b56c-74ebb6c7910b';
        if (!isFileGrant(grant)) throw new Error('Invalid backup destination fixture');
        const omit = options.has('omitBackupProfile');
        const issues = omit ? [{
          ...contractError('unsupported_config'), field: 'backupProfileOmitted', profile_id: hongKong.group.sourceId,
        }] : [{
          ...contractError('permission_denied'), field: 'backupAgeIdentity', profile_id: tokyo.group.sourceId,
        }];
        return { kind: 'backup', reply: { kind: 'export', receipt: {
          writtenProfiles: profiles.size - Number(omit),
          destination: { kind: 'localFile', grant },
          issues,
        } } };
      }
      const previewId = '43e2c7ba-de31-4a35-935e-0272b91be083';
      if (!isRestorePreviewId(previewId)) throw new Error('Invalid restore fixture');
      const ids = [hongKong.group.sourceId, tokyo.group.sourceId];
      const profileIssue = { ...contractError('permission_denied'), field: 'ageCredential', profile_id: tokyo.group.sourceId };
      const presetIssue = { ...contractError('unsupported_config'), field: 'legacyUserAgentPresetsInvalid' };
      const tlsConsent = { ...contractError('permission_denied'), field: 'legacyCertificateConsent' };
      const themeIssue = (field: string) => ({ ...contractError('unsupported_config'), field });
      if (action.action.kind === 'previewSnippet' || (action.action.kind === 'preview'
        && (action.action.source.kind === 'localFile'
          || (webDavVersion > 0 && action.action.source.accountId === webDavAccount?.id)))) {
        const { scope, policy } = action.action;
        const settingsIssues = legacyAppearance
          ? [themeIssue(settings.appearance.theme ? 'legacyThemeExisting' : 'legacyThemeAvailable')]
          : [presetIssue, tlsConsent];
        return { kind: 'backup', reply: { kind: 'preview', preview: {
          previewId, scope, policy, compatibleProfileIds: scope.profiles ? ids : [],
          availableRuleSyncModes: ['localOnly'], retainedDestinationRules: 0,
          issues: [...(scope.profiles ? [profileIssue] : []), ...(scope.settings ? settingsIssues : [])],
        } } };
      }
      if (action.action.kind === 'restore' && action.action.request.previewId === previewId) {
        const { scope } = action.action.request;
        const savedRevision = fixtureName === 'empty' && scope.profiles ? nextRevision() : initialRevision();
        if (fixtureName === 'empty' && scope.profiles) {
          profiles.set(hongKong.group.sourceId, profileDetail(hongKong.group.sourceId, {
            label: '青屿网络', format: 'yaml', content: 'mode: rule\n', resources: [],
          }, savedRevision));
          profiles.set(tokyo.group.sourceId, profileDetail(tokyo.group.sourceId, {
            label: '星河网络', format: 'yaml', content: 'mode: rule\n', resources: [],
          }, savedRevision));
          enabledIds = [hongKong.group.sourceId];
          const { config, core } = await client.readState();
          emit({ kind: 'applied', config: { ...config, savedRevision }, core });
        }
        const restoreTheme = legacyAppearance && !settings.appearance.theme;
        const settingsIssues = legacyAppearance
          ? [themeIssue(restoreTheme ? 'legacyThemeRestored' : 'legacyThemeExisting')]
          : [presetIssue, { ...presetIssue, field: action.action.request.allowUnverifiedSubscriptionTls ? 'legacyCertificateDisabled' : 'legacyCertificateUnchanged' }];
        if (scope.settings) {
          settings = {
            ...settings,
            revision: nextRevision(),
            ...(restoreTheme ? { appearance: { theme: 'dark' } } : {}),
            network: { ...settings.network, subscriptionUserAgentPresets: ['LegacyPreset/2.0'],
              ...(action.action.request.allowUnverifiedSubscriptionTls ? { subscriptionCheckCertificate: false } : {}) },
          };
        }
        return { kind: 'backup', reply: { kind: 'restore', receipt: {
          previewId, savedRevision, restoredProfileIds: scope.profiles ? ids : [],
          issues: [...(scope.profiles ? [profileIssue] : []), ...(scope.settings ? settingsIssues : [])],
        } } };
      }
      throw contractError('unsupported_config');
    }
    case 'native':
      if (fixtureName === 'tunNeedsSignedPackage' && action.action.kind === 'checkTunPackage') {
        const installed = new URLSearchParams(location.search).has('installedTunPackage');
        return { kind: 'native', reply: { kind: 'tunPackage', status: installed ? 'installed' : 'missing' } };
      }
      if (fixtureName === 'tunNeedsSignedPackage' && action.action.kind === 'installTunPackage') {
        document.documentElement.dataset.tunInstaller = 'requested';
        if (new URLSearchParams(location.search).has('noTunRelease')) {
          throw { ...contractError('unsupported_config', true), field: 'tunInstallerUnavailable' };
        }
        return { kind: 'native', reply: { kind: 'tunPackage', status: 'installerOpened' } };
      }
      if (applicationRouting && action.action.kind === 'selectApplication') {
        const dataset = document.documentElement.dataset;
        const applicationId = dataset.applicationPicker === 'cancelled' ? 'Notes.exe' : null;
        dataset.applicationPicker = applicationId ? 'selected' : 'cancelled';
        return { kind: 'native', reply: { kind: 'application', applicationId } };
      }
      if (fixtureName === 'profileTransfer' && action.action.kind === 'showSubscriptionQr') {
        const { id } = action.action;
        if (id !== subscriptionSchedule.id) throw contractError('validation_failed');
        if (new URLSearchParams(location.search).has('longQrLink')) {
          throw { ...contractError('validation_failed'), field: 'subscriptionQrSize' };
        }
        const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a3iYAAAAASUVORK5CYII=';
        return { kind: 'native', reply: { kind: 'subscriptionQr', id, png } };
      }
      if (fixtureName === 'profileTransfer' && action.action.kind === 'copySubscriptionLink') {
        const { id } = action.action;
        document.documentElement.dataset.copiedProfile = id;
        return { kind: 'native', reply: { kind: 'subscriptionLinkCopied', id } };
      }
      if (fixtureName === 'profileTransfer' && action.action.kind === 'exportProfile') {
        const { id, expected } = action.action;
        if (getProfile(id).summary.draftRevision !== expected) throw contractError('version_conflict', true);
        const dataset = document.documentElement.dataset;
        const saved = dataset.exportedProfile === 'cancelled';
        dataset.exportedProfile = saved ? id : 'cancelled';
        return { kind: 'native', reply: { kind: 'profileExported', id, saved } };
      }
      if (action.action.kind === 'scanQrImage' && fixtureName === 'qrImport') {
        const dataset = document.documentElement.dataset;
        const last = dataset.qrPicker;
        dataset.qrPicker = last === undefined ? 'cancelled' : last === 'cancelled' ? 'invalid' : 'selected';
        if (dataset.qrPicker === 'invalid') throw { ...contractError('validation_failed'), field: 'qrImage' };
        return { kind: 'native', reply: { kind: 'qr', content: last ? 'https://qr-import.test/subscription' : null } };
      }
      if (action.action.kind === 'selectScriptFile' &&
        (fixtureName === 'scriptPreview' || fixtureName === 'scriptPending' || fixtureName === 'profileResources')) {
        const grant = crypto.randomUUID();
        if (!isFileGrant(grant)) throw new Error('Invalid script grant fixture');
        scriptGrants.set(grant, action.action.saveFor ?? null);
        return { kind: 'native', reply: { kind: 'file', grant } };
      }
      if (action.action.kind === 'selectFile' && (legacyAppearance || fixtureName === 'filePending'
        || fixtureName === 'connected' || fixtureName === 'empty')) {
        const grant = '3a13cc57-91c5-4fc3-b56c-74ebb6c7910b';
        if (!isFileGrant(grant)) throw new Error('Invalid file grant fixture');
        document.documentElement.dataset.filePicker = 'open';
        if (fixtureName === 'filePending') await new Promise<void>((resolve) => window.addEventListener('flclash:e2e:file', () => resolve(), { once: true }));
        document.documentElement.dataset.filePicker = 'returned';
        return { kind: 'native', reply: { kind: 'file', grant } };
      }
      if (action.action.kind !== 'openPermission') throw contractError('unsupported_config');
      return { kind: 'native', reply: { kind: 'permission', capability: action.action.capability, granted: false } };
    case 'runtime':
      return { kind: 'runtime', reply: await writeRuntime(requestId, action.action) };
    case 'profiles':
      if (action.action.kind === 'import' && fixtureName === 'ageImport') {
        const { ageIdentity, items, label } = action.action;
        const dataset = document.documentElement.dataset;
        const retry = dataset.importRequest === requestId;
        dataset.importRequest = requestId;
        const detail = getProfile(hongKong.group.sourceId);
        const profile = label ? { ...detail.summary, label } : detail.summary;
        const pastedKey = new URLSearchParams(location.search).has('pasteIdentity');
        return { kind: 'profiles', reply: { kind: 'import', results: items.map((_, index) =>
          (pastedKey ? ageIdentity === 'AGE-SECRET-KEY-FIXTURE' : index === 0 || retry) ? { kind: 'imported', profile } :
            { kind: 'failed', error: {
              ...contractError(!pastedKey && index === 1 ? 'validation_failed' : 'permission_denied'),
              field: 'ageCredential',
            } }) } };
      }
      return { kind: 'profiles', reply: await writeProfiles(action.action) };
    case 'settings':
      return { kind: 'settings', reply: await writeSettings(action.action) };
    case 'editor':
      return { kind: 'editor', reply: writeEditor(requestId, action.action) };
    case 'records':
      if (fixtureName !== 'diagnostics') throw contractError('unsupported_config');
      return { kind: 'records', reply: writeRecords(action.action) };
    default:
      throw contractError('unsupported_config');
  }
}

function writeRecords(action: RecordAction): RecordWriteReply {
  document.documentElement.dataset.recordCommand = action.kind;
  if (action.kind === 'exportLogs') {
    document.documentElement.dataset.recordRange = JSON.stringify(action.range);
    if (new URLSearchParams(location.search).has('cancelLogs')) {
      return { kind: 'logExportCancelled' };
    }
    const destination = '3a13cc57-91c5-4fc3-b56c-74ebb6c7910b';
    if (!isFileGrant(destination)) throw new Error('Invalid export grant fixture');
    const rows = records.filter((row) => row.kind === 'log'
      && Date.parse(row.observedAt) >= Date.parse(action.range.from)
      && Date.parse(row.observedAt) < Date.parse(action.range.until)).length;
    return { kind: 'exportLogs', destination, rows };
  }
  if (action.kind === 'clearDns') {
    for (let index = records.length - 1; index >= 0; index--) {
      if (records[index]?.kind === 'dns') records.splice(index, 1);
    }
    return { kind: 'dnsCleared' };
  }
  for (const [index, row] of records.entries()) {
    if (row.kind === 'connection' && (action.kind === 'closeAll' || action.id === row.id)) {
      records[index] = { ...row, active: false };
    }
  }
  return action.kind === 'closeAll' ? { kind: 'closedAll' } : { kind: 'closed', id: action.id };
}

let snapshotReads = 0;
class FixtureClient extends MockAppClient {
  async snapshot(): Promise<AppSnapshot> {
    document.documentElement.dataset.snapshotReads = String(++snapshotReads);
    return hostSnapshotAheadOfEvents ?? super.snapshot();
  }

  async readState(): Promise<RuntimeState> {
    return (await super.snapshot()).state;
  }
}
const client = new FixtureClient(initial, { read, write });

if (fixtureName === 'start') {
  window.addEventListener('flclash:e2e:confirm', () => emit({ kind: 'takeover', takeover: connected.state.takeover }), { once: true });
}

if (fixtureName === 'stopAfterSuspend') {
  window.addEventListener('flclash:e2e:suspend', () => {
    emit({ kind: 'takeover', takeover: empty.state.takeover });
    emit({ kind: 'applied', core: disconnected.state.core, config: disconnected.state.config });
    emit({ kind: 'phase', phase: { kind: 'suspended' } });
  }, { once: true });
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
