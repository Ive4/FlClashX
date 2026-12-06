import type {
  BackupLocation,
  GroupOrNode,
  GroupRef,
  ReadReply,
  ReadRequest,
  RestoreScope,
  WriteReply,
  WriteRequest,
} from './generated.ts';

export function matchesReadReply(request: ReadRequest, reply: ReadReply): boolean {
  switch (request.kind) {
    case 'runtime': return reply.kind === 'runtime';
    case 'settings': {
      switch (request.query.kind) {
        case 'get': return reply.kind === 'settings';
        case 'applicationGroups': return reply.kind === 'applicationGroups';
        case 'webDav': return reply.kind === 'webDav';
        case 'snippetAccount': return reply.kind === 'snippetAccount'
          && reply.provider === request.query.provider
          && (reply.account === null || reply.account.provider === request.query.provider);
      }
    }
    case 'profiles': {
      if (reply.kind !== 'profiles') return false;
      const { query } = request;
      const result = reply.reply;
      switch (query.kind) {
        case 'list': return result.kind === 'list';
        case 'detail': return result.kind === 'detail' && result.detail.summary.id === query.id;
        case 'resources': return result.kind === 'resources' && result.resources.id === query.id;
        case 'preview': return result.kind === 'preview'
          && result.preview.id === query.id
          && result.preview.revision === query.revision;
      }
    }
    case 'editor': return reply.kind === 'editor'
      && reply.reply.kind === request.query.kind
      && reply.reply.document === request.query.document
      && reply.reply.version === request.query.version
      && reply.reply.generation === request.query.generation;
    case 'records': {
      if (reply.kind !== 'records') return false;
      const { query } = request;
      const result = reply.reply;
      switch (query.kind) {
        case 'detail': return result.kind === 'detail' && result.row.id === query.id;
        case 'page': {
          if (result.kind !== 'page') return false;
          const feed = query.query.feed;
          const expected = { recent: 'connection', active: 'connection', dns: 'dns', logs: 'log' }[feed];
          return result.page.rows.every((row) => row.kind === expected);
        }
      }
    }
  }
}

function sameGroup(left: GroupRef, right: GroupRef): boolean {
  return left.sourceId === right.sourceId && left.name === right.name;
}

function sameTarget(left: GroupOrNode, right: GroupOrNode): boolean {
  if (left.kind === 'group') return right.kind === 'group' && sameGroup(left.group, right.group);
  return right.kind === 'node'
    && sameGroup(left.node.group, right.node.group)
    && left.node.name === right.node.name;
}

function sameScope(left: RestoreScope, right: RestoreScope): boolean {
  return left.profiles === right.profiles
    && left.settings === right.settings
    && left.applicationRules === right.applicationRules;
}

function sameDestination(left: BackupLocation, right: BackupLocation): boolean {
  if (left.kind === 'localFile') return right.kind === 'localFile' && left.grant === right.grant;
  return right.kind === 'cloudAccount' && left.accountId === right.accountId;
}

export function matchesWriteReply(request: WriteRequest, reply: WriteReply): boolean {
  const { requestId, action: requestAction } = request;
  switch (requestAction.kind) {
    case 'runtime': {
      if (reply.kind !== 'runtime') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'setConnection':
        case 'startWithSystemProxy':
        case 'retryWithPort': return result.kind === 'host' && result.receipt.requestId === requestId;
        case 'setMode': return result.kind === 'core' && result.reply.kind === 'modeSet'
          && result.reply.mode === action.mode;
        case 'selectNode': return result.kind === 'core' && result.reply.kind === 'nodeSelected'
          && sameGroup(result.reply.node.group, action.node.group)
          && result.reply.node.name === action.node.name;
        case 'testDelay': return result.kind === 'core'
          && result.reply.kind === 'delay'
          && sameTarget(action.target, result.reply.target);
      }
    }
    case 'profiles': {
      if (reply.kind !== 'profiles') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'import': return result.kind === 'import' && result.results.length === action.items.length;
        case 'importLocalProxy': return result.kind === 'import' && result.results.length === 1;
        case 'refresh': return result.kind === 'refresh'
          && (!action.ids.length || (result.profiles.every(({ id }) => action.ids.includes(id))
            && result.issues.every(({ profile_id }) => profile_id === null || action.ids.includes(profile_id))));
        case 'saveDraft': return result.kind === 'saveDraft' && result.profile.id === action.id;
        case 'repairSubscription': return result.kind === 'repairSubscription' && result.profile.id === action.id;
        case 'saveSubscriptionSchedule': return result.kind === 'saveSubscriptionSchedule'
          && result.schedule.id === action.expected.id && result.schedule.autoUpdate === action.autoUpdate
          && result.schedule.intervalSeconds === (action.intervalSeconds ?? action.expected.intervalSeconds);
        case 'saveRuleProviderFile': return result.kind === 'saveDraft' && result.profile.id === action.target.id;
        case 'previewScript': return result.kind === 'previewScript'
          && result.id === action.id && result.expected === action.expected;
        case 'saveScript': return result.kind === 'saveScript'
          && result.id === action.id && result.expected === action.expected;
        case 'previewSavedScript': return result.kind === 'previewSavedScript'
          && result.id === action.id && result.expected === action.expected
          && result.scriptRevision === action.scriptRevision;
        case 'setEnabled': return result.kind === 'setEnabled'
          && result.list.enabledIds.length === action.ids.length
          && result.list.enabledIds.every((id, index) => id === action.ids[index]);
        case 'reorder': return result.kind === 'reorder' && result.list.profiles.length === action.ids.length
          && result.list.profiles.every(({ id }, index) => id === action.ids[index]);
        case 'delete': return result.kind === 'delete' && result.id === action.id
          && !result.list.profiles.some(({ id }) => id === action.id) && !result.list.enabledIds.includes(action.id);
        case 'apply': return result.kind === 'apply' && result.receipt.savedRevision === action.revision;
      }
    }
    case 'settings': {
      if (reply.kind !== 'settings') return false;
      const { action } = requestAction;
      switch (action.kind) {
        case 'save': return reply.reply.kind === 'save';
        case 'confirmReconnect': return reply.reply.kind === 'confirmReconnect'
          && reply.reply.receipt.savedRevision === action.revision;
        case 'setLaunchAtLogin': return reply.reply.kind === 'setLaunchAtLogin' && (action.enabled
          ? reply.reply.status.kind === 'registered' || reply.reply.status.kind === 'requiresApproval'
          : reply.reply.status.kind === 'disabled');
      }
    }
    case 'editor': {
      if (reply.kind !== 'editor') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'open': return result.kind === 'opened'
          && String(result.document) === String(requestId) && result.version === 0;
        case 'replace': return result.kind === 'replaced' && result.document === action.document
          && result.version === action.version + (action.start === action.end && !action.text ? 0 : 1);
        case 'release': return result.kind === 'released' && result.document === action.document;
      }
    }
    case 'records': {
      if (reply.kind !== 'records') return false;
      const { action } = requestAction;
      switch (action.kind) {
        case 'close': return reply.reply.kind === 'closed' && reply.reply.id === action.id;
        case 'closeAll': return reply.reply.kind === 'closedAll';
        case 'clearDns': return reply.reply.kind === 'dnsCleared';
        case 'exportLogs': return reply.reply.kind === 'exportLogs' || reply.reply.kind === 'logExportCancelled';
      }
    }
    case 'backup': {
      if (reply.kind !== 'backup') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'preview':
        case 'previewSnippet': return result.kind === 'preview'
          && result.preview.policy === action.policy
          && sameScope(result.preview.scope, action.scope);
        case 'restore': return result.kind === 'restore'
          && result.receipt.previewId === action.request.previewId;
        case 'export': return result.kind === 'export'
          && sameDestination(result.receipt.destination, action.destination);
        case 'exportLocal': return result.kind === 'exportCancelled'
          || (result.kind === 'export' && result.receipt.destination.kind === 'localFile');
        case 'saveWebDav': return result.kind === 'webDavAccount'
          && String(result.account?.id) === String(requestId);
        case 'removeWebDav': return result.kind === 'webDavAccount' && result.account === null;
        case 'inspectWebDav': return result.kind === 'webDavStatus' && result.account === action.account;
        case 'connectSnippet': return result.kind === 'snippetAccount'
          && result.provider === action.provider && result.account?.provider === action.provider
          && String(result.account.id) === String(requestId);
        case 'disconnectSnippet': return result.kind === 'snippetAccount'
          && result.provider === action.provider && result.account === null;
        case 'beginSnippetAuthorization': return result.kind === 'snippetAuthorization'
          && result.challenge.provider === action.provider && result.challenge.id === requestId;
        case 'pollSnippetAuthorization': return result.kind === 'snippetAuthorization'
          ? result.challenge.provider === action.provider && result.challenge.id === action.authorization
          : result.kind === 'snippetAccount' && result.provider === action.provider
            && result.account?.provider === action.provider && String(result.account.id) === String(requestId);
        case 'openSnippetAuthorization':
        case 'cancelSnippetAuthorization': return result.kind === 'snippetAuthorizationAck'
          && result.authorization === action.authorization;
        case 'listSnippets': return result.kind === 'snippets' && result.account === action.account;
        case 'uploadSnippet': return result.kind === 'snippetUploaded'
          && result.receipt.account === action.account
          && (action.target === null || result.receipt.backup.id === action.target.id);
      }
    }
    case 'native': {
      if (reply.kind !== 'native') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'openPermission': return result.kind === 'permission'
          && result.capability === action.capability;
        case 'scanQr':
        case 'scanQrImage': return result.kind === 'qr';
        case 'copySubscriptionLink': return result.kind === 'subscriptionLinkCopied' && result.id === action.id;
        case 'showSubscriptionQr': return result.kind === 'subscriptionQr' && result.id === action.id;
        case 'exportProfile': return result.kind === 'profileExported' && result.id === action.id;
        case 'selectApplication': return result.kind === 'application';
        case 'selectFile':
        case 'selectRuleProviderFile':
        case 'selectScriptFile': return result.kind === 'file';
        case 'checkTunPackage': return result.kind === 'tunPackage' && result.status !== 'installerOpened';
        case 'installTunPackage': return result.kind === 'tunPackage' && result.status !== 'missing';
        case 'prepareClearData': return result.kind === 'clearDataPrepared';
        case 'confirmClearData':
        case 'exit': return result.kind === 'ack' && result.receipt.requestId === requestId;
      }
    }
    case 'update': {
      if (reply.kind !== 'update') return false;
      const { action } = requestAction;
      const result = reply.reply;
      switch (action.kind) {
        case 'check': return result.kind === 'current' || result.kind === 'available';
        case 'install': return result.kind === 'installed' && result.offerId === action.offerId;
      }
    }
  }
}
