import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Link } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { AppError, RequestId, RestorePreview, RestoreReceipt } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';

type Stage = { kind: 'choose' | 'checking' | 'readFailed' }
  | { kind: 'preview'; preview: RestorePreview; confirmation: RequestId }
  | { kind: 'done'; receipt: RestoreReceipt }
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
      case 'legacySnapshot': return '请完全退出旧版 FlClash，再重新选择数据库';
      case 'previewId': return '预览已失效，请重新选择源文件';
      case 'legacyProfiles': return `配置 ${reason.profile_id ?? ''} 的 ID 或名称已存在，本次恢复已取消`;
    }
  }
  return errorMessage(reason);
}

function issueMessage(issue: AppError) {
  if (issue.field === 'ageCredential') return `配置 ${issue.profile_id} 需要重新授权 age 身份`;
  if (issue.field === 'legacyScripts') return '备份中的脚本仍保存在原文件中。';
  if (issue.field === 'legacyProviders') return '备份中的 Provider 资源仍保存在原文件中。';
  if (issue.field === 'legacySecureFiles') return '备份中的证书及其他受保护文件仍保存在原文件中。';
  if (issue.field === 'legacyOtherFiles') return '备份中的其他资源仍保存在原文件中。';
  if (issue.field === 'legacyLocalProfiles') return '备份中的本地文件和自定义配置仍保存在原文件中。';
  return restoreError(issue);
}

export function LegacyRestorePage({ client, enabled }: { client: AppClient; enabled: boolean }) {
  const [stage, setStage] = useState<Stage>({ kind: 'checking' });
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const [check, setCheck] = useState(0);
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
    const file = await client.write({ requestId: newRequestId(), action: { kind: 'native', action: { kind: 'selectFile' } } });
    if (!mounted.current || file.kind !== 'native' || file.reply.kind !== 'file' || !file.reply.grant) return;
    const result = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action: {
      kind: 'preview', source: { kind: 'localFile', grant: file.reply.grant },
      scope: { profiles: true, settings: false, applicationRules: false }, policy: 'keepExisting',
    } } });
    if (mounted.current && result.kind === 'backup' && result.reply.kind === 'preview') {
      setStage({ kind: 'preview', preview: result.reply.preview, confirmation: newRequestId() });
    }
  }

  async function confirm() {
    if (stage.kind !== 'preview') return;
    const { previewId, scope, policy } = stage.preview;
    const result = await client.write({ requestId: stage.confirmation, action: { kind: 'backup', action: {
      kind: 'restore', request: { previewId, scope, policy, applicationRuleSyncMode: 'localOnly' },
    } } });
    if (mounted.current && result.kind === 'backup' && result.reply.kind === 'restore') {
      setStage({ kind: 'done', receipt: result.reply.receipt });
    }
  }

  const issues = stage.kind === 'preview' ? stage.preview.issues : stage.kind === 'done' ? stage.receipt.issues : [];
  return <>
    <PageTitle back={{ to: '/settings', label: '设置' }}>恢复旧版订阅</PageTitle>
    <Card className="space-y-3 p-4">
      <p>选择旧版 FlClash 导出的 tar.xz 或 ZIP 备份。也可完全退出旧版 FlClash 后选择数据目录中的 database.sqlite。</p>
      {navigator.userAgent.includes('Windows') && <p className="ios-detail">Windows 默认位置为 <code>{'%APPDATA%\\com.follow\\clash\\database.sqlite'}</code>。</p>}
      <p className="ios-detail">备份支持普通和 age 加密订阅。直接选择数据库时，仅恢复 age 加密订阅。遇到相同的配置 ID 或名称时，整批恢复将取消。</p>
      <Button variant="outline" disabled={!enabled || pending || (stage.kind === 'checking' || stage.kind === 'readFailed' || stage.kind === 'diagnostic')} onClick={() => void run(select)}>选择旧版数据库或备份</Button>
      {stage.kind === 'readFailed' && <Button variant="plain" onClick={() => setCheck((value) => value + 1)}>重新读取</Button>}
      {stage.kind === 'preview' && <>
        <p role="status">可恢复 {stage.preview.compatibleProfileIds.length} 个订阅</p>
        <Button disabled={!enabled || pending || !stage.preview.compatibleProfileIds.length} onClick={() => void run(confirm)}>确认恢复</Button>
      </>}
      {stage.kind === 'done' && <>
        <p role="status">已恢复 {stage.receipt.restoredProfileIds.length} 个订阅</p>
        <Button asChild variant="outline"><Link to="/profiles">查看配置</Link></Button>
      </>}
      {issues.map((issue) => <p key={`${issue.field}:${issue.profile_id}`} role="status">{issueMessage(issue)}</p>)}
      {error && <p role="alert" className="text-error">{error}</p>}
    </Card>
  </>;
}
