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
        return '请选择旧版 FlClash 的 database.sqlite（支持数据库版本 23 至 26）';
      case 'legacySnapshot': return '请完全退出旧版 FlClash，再重新选择数据库';
      case 'previewId': return '预览已失效，请重新选择数据库';
      case 'legacyProfiles': return `配置 ${reason.profile_id ?? ''} 的 ID 或名称已存在，本次恢复已取消`;
    }
  }
  return errorMessage(reason);
}

function issueMessage(issue: AppError) {
  if (issue.field === 'ageCredential') return `配置 ${issue.profile_id} 需要重新授权 age 身份`;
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
    <PageTitle back={{ to: '/settings', label: '设置' }}>恢复旧版加密订阅</PageTitle>
    <Card className="space-y-3 p-4">
      <p>完全退出旧版 FlClash 后，选择其数据目录中的 database.sqlite。保留同目录下的 profiles 文件夹和设置文件。</p>
      {navigator.userAgent.includes('Windows') && <p className="ios-detail">Windows 默认位置为 <code>{'%APPDATA%\\com.follow\\clash\\database.sqlite'}</code>。</p>}
      <p className="ios-detail">仅恢复 age 加密订阅。遇到相同的配置 ID 或名称时，整批恢复将取消。</p>
      <Button variant="outline" disabled={!enabled || pending || (stage.kind === 'checking' || stage.kind === 'readFailed' || stage.kind === 'diagnostic')} onClick={() => void run(select)}>选择旧版数据库</Button>
      {stage.kind === 'readFailed' && <Button variant="plain" onClick={() => setCheck((value) => value + 1)}>重新读取</Button>}
      {stage.kind === 'preview' && <>
        <p role="status">可恢复 {stage.preview.compatibleProfileIds.length} 个订阅</p>
        <Button disabled={!enabled || pending || !stage.preview.compatibleProfileIds.length} onClick={() => void run(confirm)}>确认恢复</Button>
      </>}
      {stage.kind === 'done' && <>
        <p role="status">已恢复 {stage.receipt.restoredProfileIds.length} 个订阅</p>
        <Button asChild variant="outline"><Link to="/profiles">查看配置</Link></Button>
      </>}
      {issues.map((issue) => <p key={issue.profile_id} role="status">{issueMessage(issue)}</p>)}
      {error && <p role="alert" className="text-error">{error}</p>}
    </Card>
  </>;
}
