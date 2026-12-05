import { useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { AppError, ExportReceipt, SessionId } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink } from '../components/ui/ios-grouped';
import { profileListRequest } from '../profiles/profile-activation';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';

export function exportIssueMessage(issue: AppError, label?: string) {
  if (issue.field === 'backupProfileOmitted') return `配置 ${label ?? issue.profile_id ?? ''} 包含此备份无法恢复的内容，已跳过。`;
  if (issue.field === 'backupAgeIdentity') return `配置 ${label ?? issue.profile_id ?? ''} 已备份密文，恢复后需重新授权 age 身份。`;
  if (issue.field === 'backupSettingsOmitted') return '应用分流规则、网络覆写和桌面快捷键保留在本机。';
  return errorMessage(issue);
}

export function LocalBackupPage({ client, session, enabled }: {
  client: AppClient; session: SessionId | null; enabled: boolean;
}) {
  const state = useAppRead(client, profileListRequest, session, { enabled });
  const ready = enabled && state.kind === 'success';
  const profiles = state.kind === 'success' && state.reply.kind === 'profiles' && state.reply.reply.kind === 'list'
    ? state.reply.reply.list.profiles : [];
  const labels = new Map(profiles.map(({ id, label }) => [id, label]));
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  const [result, setResult] = useState<ExportReceipt | 'cancelled'>();
  const [error, setError] = useState<string>();

  async function save() {
    if (!ready || busy.current) return;
    busy.current = true;
    setPending(true);
    setError(undefined);
    setResult(undefined);
    try {
      const reply = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action: { kind: 'exportLocal' } } });
      if (reply.kind === 'backup' && reply.reply.kind === 'export') setResult(reply.reply.receipt);
      if (reply.kind === 'backup' && reply.reply.kind === 'exportCancelled') setResult('cancelled');
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>本地备份</PageTitle>
      <div className="ios-stack">
        <Card className="ios-stack p-4">
          <p>将可移植的订阅、配置、脚本、主题和订阅下载设置导出为 ZIP。文件可能包含订阅地址或配置中的认证信息。</p>
          <Button disabled={!ready || pending} onClick={() => void save()}>{pending ? '正在导出' : '导出本地备份'}</Button>
          {state.kind === 'error' && <p className="text-error" role="alert">{errorMessage(state.error)}</p>}
          {error && <p className="text-error" role="alert">{error}</p>}
          {result === 'cancelled' && <p className="ios-detail" role="status">已取消导出</p>}
          {result && result !== 'cancelled' && (
            <div className="ios-stack">
              <p role="status">备份已保存，包含 {result.writtenProfiles} 个配置。</p>
              {!!result.issues?.length && <ul className="list-disc space-y-1 ps-5 ios-detail">
                {result.issues.map((issue, index) => (
                  <li key={index}>{exportIssueMessage(issue, issue.profile_id ? labels.get(issue.profile_id) : undefined)}</li>
                ))}
              </ul>}
            </div>
          )}
        </Card>
        {ready && <IosGroupedSection>
          <IosGroupLink to="/settings/legacy-restore?from=localBackup" label="从本地备份恢复" />
        </IosGroupedSection>}
      </div>
    </>
  );
}
