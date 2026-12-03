import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Link, useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  AppError, BackupAction, BackupLocation, CloudAccountId, RequestId, RestorePreview,
  RestoreReceipt, RestoreScope, SnippetBackup, SnippetProvider,
} from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { Switch } from '../components/ui/switch';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';

type Stage = { kind: 'choose' | 'checking' | 'readFailed' }
  | { kind: 'preview'; preview: RestorePreview; confirmation: RequestId; allowUnverified: boolean }
  | { kind: 'done'; receipt: RestoreReceipt; scope: RestoreScope }
  | { kind: 'diagnostic' };

function restoreError(reason: unknown) {
  if (isAppError(reason)) {
    switch (reason.field) {
      case 'diagnosticMode': return '诊断模式下无法恢复订阅。请以常规模式重新打开应用。';
      case 'fileGrant': case 'legacyDatabase': case 'legacySchema':
        return '请选择旧版 FlClash 数据库或本地备份。';
      case 'legacyArchive': return '备份格式无效或内容损坏。请选择旧版 FlClash 导出的 tar.xz 或 ZIP 备份。';
      case 'legacyArchiveSize': return '备份超过可恢复的大小上限。';
      case 'legacyBackupVersion': return '此备份的数据版本暂不支持恢复。';
      case 'legacySettingsArchive': return '请用 ZIP 或 tar.xz 备份恢复设置。';
      case 'legacySnapshot': return '请完全退出旧版 FlClash，再重新选择数据库';
      case 'previewId': return '预览已失效，请重新选择源文件';
      case 'legacyProfiles': return `配置 ${reason.profile_id ?? ''} 的 ID 或名称已存在，本次恢复已取消`;
    }
  }
  return errorMessage(reason);
}

function issueMessage(issue: AppError) {
  if (issue.field === 'ageCredential') return `配置 ${issue.profile_id} 需要重新授权 age 身份`;
  if (issue.field === 'legacyCertificateInvalid') return '备份中的证书校验设置无效，已保留当前设置。';
  if (issue.field === 'legacyCertificateDisabled') return '订阅下载的 TLS 证书校验已关闭。';
  if (issue.field === 'legacyCertificateKeptDisabled') return '本机订阅下载已关闭 TLS 证书校验，恢复时保留了此设置。';
  if (issue.field === 'legacyCertificateUnchanged') return '已保留当前的订阅 TLS 证书校验设置。';
  if (issue.field === 'legacyScripts') return '部分脚本未能随配置恢复，请保留原备份。';
  if (issue.field === 'legacyProviders') return '备份中的 Provider 资源仍保存在原文件中。';
  if (issue.field === 'legacySecureFiles') return '备份中的证书及其他受保护文件仍保存在原文件中。';
  if (issue.field === 'legacyOtherFiles') return '备份中的其他资源仍保存在原文件中。';
  if (issue.field === 'legacyLocalProfiles') return '部分本地配置包含未支持的规则、覆写或外部资源，或缺少可读的 YAML。已跳过这些配置，它们仍保存在原备份中。';
  if (issue.field === 'legacyUserAgentInvalid') return '备份中的 User-Agent 格式不支持，保留当前值。';
  if (issue.field === 'legacyUserAgentMissing') return '备份未设置自定义 User-Agent，保留当前值。';
  if (issue.field === 'legacyUserAgentPresets') return '自建的 User-Agent 预设仍保存在原备份中。';
  if (issue.field === 'legacyUserAgentPresetsInvalid') return '备份中格式不支持的 User-Agent 预设已跳过。';
  if (issue.field === 'legacyUserAgentExisting') return '已保留当前自定义的 User-Agent。';
  if (issue.field === 'legacyThemeAvailable') return '确认后将恢复备份中的主题。';
  if (issue.field === 'legacyThemeRestored') return '已恢复备份中的主题。';
  if (issue.field === 'legacyThemeExisting') return '保留本机已选择的主题。';
  if (issue.field === 'legacyThemeInvalid') return '备份中的主题无效，保留本机设置。';
  return restoreError(issue);
}

export function LegacyRestorePage({ client, enabled, onThemeSaved, cloudAccount, snippet }: {
  client: AppClient;
  enabled: boolean;
  onThemeSaved: () => void;
  cloudAccount?: CloudAccountId;
  snippet?: { account: CloudAccountId; backup: SnippetBackup; provider: SnippetProvider };
}) {
  const [params] = useSearchParams();
  const localBackup = params.get('from') === 'localBackup';
  const provider = snippet ? (snippet.provider === 'github' ? 'GitHub' : 'Gitee') : undefined;
  const [password, setPassword] = useState('');
  const [stage, setStage] = useState<Stage>({ kind: 'checking' });
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const [check, setCheck] = useState(0);
  const [scope, setScope] = useState<RestoreScope>({ profiles: true, settings: false, applicationRules: false });
  const busy = useRef(false);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => {
    if (!enabled) return;
    let current = true;
    setStage({ kind: 'checking' });
    setError('');
    void client.read({ kind: 'profiles', query: { kind: 'list' } }).then(() => {
      if (current) setStage({ kind: 'choose' });
    }).catch((reason: unknown) => {
      if (!current) return;
      setError(restoreError(reason));
      setStage(isAppError(reason) && reason.code === 'unsupported_config' ? { kind: 'diagnostic' } : { kind: 'readFailed' });
    });
    return () => { current = false; };
  }, [client, enabled, check]);

  async function run(operation: () => Promise<void>) {
    if (!enabled || busy.current) return;
    busy.current = true;
    setPending(true);
    setError('');
    try { await operation(); }
    catch (reason) {
      if (mounted.current) {
        setError(restoreError(reason));
        if (isAppError(reason) && reason.field === 'diagnosticMode') setStage({ kind: 'diagnostic' });
        else if (isAppError(reason) && reason.field === 'previewId') setStage({ kind: 'choose' });
      }
    } finally {
      busy.current = false;
      if (mounted.current) setPending(false);
    }
  }

  async function select() {
    setStage({ kind: 'choose' });
    let action: BackupAction;
    if (snippet) {
      action = { kind: 'previewSnippet', account: snippet.account, backup: snippet.backup, password, scope, policy: 'keepExisting' };
      setPassword('');
    } else {
      let source: BackupLocation;
      if (cloudAccount) {
        source = { kind: 'cloudAccount', accountId: cloudAccount };
      } else {
        const file = await client.write({ requestId: newRequestId(), action: { kind: 'native', action: { kind: 'selectFile' } } });
        if (!mounted.current || file.kind !== 'native' || file.reply.kind !== 'file' || !file.reply.grant) return;
        source = { kind: 'localFile', grant: file.reply.grant };
      }
      action = { kind: 'preview', source, scope, policy: 'keepExisting' };
    }
    const result = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action } });
    if (mounted.current && result.kind === 'backup' && result.reply.kind === 'preview') {
      setStage({ kind: 'preview', preview: result.reply.preview, confirmation: newRequestId(), allowUnverified: false });
    }
  }

  async function confirm() {
    if (stage.kind !== 'preview') return;
    const { previewId, scope, policy } = stage.preview;
    const result = await client.write({ requestId: stage.confirmation, action: { kind: 'backup', action: {
      kind: 'restore', request: { previewId, scope, policy, applicationRuleSyncMode: 'localOnly',
        ...(stage.allowUnverified ? { allowUnverifiedSubscriptionTls: true } : {}) },
    } } });
    if (mounted.current && result.kind === 'backup' && result.reply.kind === 'restore') {
      const { receipt } = result.reply;
      if (receipt.issues.some((issue) => issue.field === 'legacyThemeRestored')) onThemeSaved();
      setStage({ kind: 'done', receipt, scope });
    }
  }

  function chooseScope(field: 'profiles' | 'settings', value: boolean) {
    setScope((previous) => ({ ...previous, [field]: value }));
    setStage({ kind: 'choose' });
    setError('');
  }

  const canChoose = enabled && !pending && (stage.kind === 'choose' || stage.kind === 'preview' || stage.kind === 'done');
  const issues = stage.kind === 'preview' ? stage.preview.issues : stage.kind === 'done' ? stage.receipt.issues : [];
  return <>
    <PageTitle back={snippet && provider ? { to: `/settings/${snippet.provider}`, label: provider }
      : cloudAccount ? { to: '/settings/webdav', label: 'WebDAV' }
      : localBackup ? { to: '/settings/local-backup', label: '本地备份' } : { to: '/settings', label: '设置' }}>
      {provider ? `从 ${provider} 恢复` : cloudAccount ? '从 WebDAV 恢复' : localBackup ? '从本地备份恢复' : '恢复旧版订阅'}
    </PageTitle>
    <Card className="space-y-3 p-4">
      <p>{snippet ? '输入备份密码并选择恢复范围。'
        : cloudAccount ? '选择恢复范围，然后读取 WebDAV 备份以查看预览。'
        : localBackup ? '选择 FlClashX 导出的本地 ZIP 备份，先预览并确认恢复范围。'
        : '选择旧版 FlClash 导出的 tar.xz 或 ZIP 备份。也可完全退出旧版 FlClash 后选择数据目录中的 database.sqlite。'}</p>
      {localBackup || cloudAccount || snippet ? (
        <p className="ios-detail">本地配置恢复后默认停用。关联脚本可在订阅编辑器手动运行。配置 ID 或名称冲突时，整批恢复将取消。</p>
      ) : <>
        {navigator.userAgent.includes('Windows') && <p className="ios-detail">Windows 默认位置为 <code>{'%APPDATA%\\com.follow\\clash\\database.sqlite'}</code>。</p>}
        <p className="ios-detail">备份支持普通订阅、age 加密订阅和不依赖外部资源的本地 YAML。本地配置恢复后默认停用。直接选择数据库时仅恢复 age 加密订阅。</p>
        <p className="ios-detail">数据库版本为 23 的备份也支持恢复自建配置。规则须按顺序排列，仅使用 DOMAIN、DOMAIN-SUFFIX 或 MATCH，目标为 DIRECT 或 REJECT，且没有覆写或外部资源。自建配置恢复后默认停用，可在编辑器修改规则。订阅和本地 YAML 的关联脚本可手动运行。配置 ID 或名称冲突时，整批恢复将取消。</p>
      </>}
      <div className="flex items-center justify-between gap-3">
        <label htmlFor="restore-profiles">订阅、缓存和本地配置</label>
        <Switch
          id="restore-profiles"
          checked={scope.profiles}
          disabled={!canChoose}
          onCheckedChange={(value) => chooseScope('profiles', value)}
        />
      </div>
      <div className="flex items-center justify-between gap-3">
        <label htmlFor="restore-download-settings">外观主题与订阅下载设置</label>
        <Switch
          id="restore-download-settings"
          checked={scope.settings}
          disabled={!canChoose}
          onCheckedChange={(value) => chooseScope('settings', value)}
        />
      </div>
      {scope.settings && <p className="ios-detail">将备份中的自建预设添加到当前列表。使用默认 User-Agent 时，也会恢复备份中选中的值。保留本机已选择的主题。备份中的 TLS 证书校验偏好会在预览时检查。</p>}
      {snippet && <label className="grid gap-1">备份密码
        <input className="ios-field" type="password" autoComplete="off" maxLength={2048} disabled={!canChoose}
          value={password} onChange={(event) => setPassword(event.currentTarget.value)} />
      </label>}
      <Button variant="outline" disabled={!canChoose || (!scope.profiles && !scope.settings) || (!!snippet && !password)}
        onClick={() => void run(select)}>
        {snippet ? '解密并预览' : cloudAccount ? '读取 WebDAV 备份' : localBackup ? '选择本地备份' : '选择旧版数据库或备份'}
      </Button>
      {stage.kind === 'readFailed' && <Button variant="plain" onClick={() => setCheck((value) => value + 1)}>重新读取</Button>}
      {stage.kind === 'preview' && <>
        {stage.preview.scope.profiles && <p role="status">可恢复 {stage.preview.compatibleProfileIds.length} 个配置</p>}
        {stage.preview.scope.settings && stage.preview.issues.some((issue) => issue.field === 'legacyCertificateConsent') && <div>
          <p role="status">备份中关闭了 TLS 证书校验。关闭后，订阅下载可能接受冒充订阅服务器的连接。</p>
          <label htmlFor="restore-unverified-tls" className="flex items-center justify-between gap-3">同时关闭订阅下载的 TLS 证书校验
            <Switch id="restore-unverified-tls" checked={stage.allowUnverified} disabled={!enabled || pending}
              onCheckedChange={(allowUnverified) => setStage({ ...stage, allowUnverified, confirmation: newRequestId() })} />
          </label>
        </div>}
        <Button
          disabled={!enabled || pending || (!stage.preview.scope.settings && !stage.preview.compatibleProfileIds.length)}
          onClick={() => void run(confirm)}
        >确认恢复</Button>
      </>}
      {stage.kind === 'done' && <>
        {stage.scope.profiles && <>
          <p role="status">已恢复 {stage.receipt.restoredProfileIds.length} 个配置</p>
          {stage.receipt.restoredProfileIds.length > 0 && (
            <Button asChild><Link to="/profiles?from=restore">选择并应用配置</Link></Button>
          )}
          <Button asChild variant="outline"><Link to="/profiles">查看配置</Link></Button>
        </>}
        {stage.scope.settings && <Button asChild variant="outline"><Link to="/settings/connection">查看订阅下载设置</Link></Button>}
        {stage.receipt.issues.some((issue) => issue.field === 'legacyThemeRestored' || issue.field === 'legacyThemeExisting') &&
          <Button asChild variant="outline"><Link to="/settings/appearance">查看外观设置</Link></Button>}
      </>}
      {issues.filter((issue) => issue.field !== 'legacyCertificateConsent').map((issue) => <p key={`${issue.field}:${issue.profile_id}`} role="status">{issueMessage(issue)}</p>)}
      {issues.some((issue) => issue.field === 'ageCredential') &&
        <p className="ios-detail">恢复后，在「配置」页点击该订阅的「更新」，再选择原来的 age 身份文件。</p>}
      {error && <p role="alert" className="text-error">{error}</p>}
    </Card>
  </>;
}
