import { useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  BackupAction, CloudAccountId, ExportReceipt, ReadRequest, SessionId, WebDavAccount,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection, IosGroupLink } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { profileListRequest } from '../profiles/profile-activation';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
import { LegacyRestorePage } from './LegacyRestorePage';
import { exportIssueMessage } from './LocalBackupPage';

const accountRequest = { kind: 'settings', query: { kind: 'webDav' } } satisfies ReadRequest;
type Confirmation = { kind: 'replace'; account: CloudAccountId; etag: string }
  | { kind: 'remove'; account: CloudAccountId };

export function WebDavBackupPage({ client, session, enabled, onThemeSaved }: {
  client: AppClient; session: SessionId | null; enabled: boolean; onThemeSaved: () => void;
}) {
  const [params] = useSearchParams();
  const [refresh, setRefresh] = useState(0);
  const [updated, setUpdated] = useState<WebDavAccount | null>();
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<string>();
  const [error, setError] = useState<string>();
  const [receipt, setReceipt] = useState<ExportReceipt>();
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const requestActive = useRef(false);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  const read = useAppRead(client, accountRequest, session, { enabled, refresh });
  const stored = read.kind === 'success' && read.reply.kind === 'webDav' ? read.reply.account : undefined;
  const account = updated === undefined ? stored : updated;
  const profilesRead = useAppRead(client, profileListRequest, session, { enabled: enabled && !!receipt?.issues?.length });
  const profiles = profilesRead.kind === 'success' && profilesRead.reply.kind === 'profiles' && profilesRead.reply.reply.kind === 'list'
    ? profilesRead.reply.reply.list.profiles : [];
  const profileLabels = new Map(profiles.map(({ id, label }) => [id, label]));

  if (params.has('restore') && account) {
    return <LegacyRestorePage key={account.id} client={client} enabled={enabled}
      onThemeSaved={onThemeSaved} cloudAccount={account.id} />;
  }

  async function write(action: BackupAction) {
    const answer = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action } });
    return answer.kind === 'backup' ? answer.reply : undefined;
  }

  async function run(operation: () => Promise<void>) {
    if (!enabled || requestActive.current) return;
    requestActive.current = true;
    setPending(true);
    setReceipt(undefined);
    setNotice(undefined);
    setError(undefined);
    try {
      await operation();
    } catch (reason) {
      if (mounted.current) {
        setConfirmation(undefined);
        setError(errorMessage(reason));
      }
    } finally {
      requestActive.current = false;
      if (mounted.current) setPending(false);
    }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const password = String(fields.get('password') ?? '');
    void run(async () => {
      const reply = await write({ kind: 'saveWebDav', input: {
        expected: account?.id ?? null,
        baseUrl: String(fields.get('baseUrl') ?? ''),
        fileName: String(fields.get('fileName') ?? ''),
        username: String(fields.get('username') ?? ''),
        password: fields.has('clearPassword') ? '' : password || null,
      } });
      if (mounted.current && reply?.kind === 'webDavAccount') {
        setUpdated(reply.account);
        setNotice('WebDAV 设置已保存');
      }
    });
  }

  async function upload(id: CloudAccountId, etag: string | null) {
    const reply = await write({ kind: 'export', destination: { kind: 'cloudAccount', accountId: id }, expectedEtag: etag });
    if (mounted.current && reply?.kind === 'export') setReceipt(reply.receipt);
  }

  function check(prepareUpload: boolean) {
    if (!account) return;
    const id = account.id;
    void run(async () => {
      const reply = await write({ kind: 'inspectWebDav', account: id });
      if (!mounted.current || reply?.kind !== 'webDavStatus') return;
      if (!prepareUpload) {
        setNotice(reply.file ? 'WebDAV 已连接，找到备份' : 'WebDAV 已连接，尚无备份');
      } else if (reply.file === null) {
        await upload(id, null);
      } else if (reply.file.etag) {
        setConfirmation({ kind: 'replace', account: id, etag: reply.file.etag });
      } else {
        setError('远端文件缺少可用于校验的版本标识，请换一个备份文件名。');
      }
    });
  }

  function confirm() {
    if (!confirmation) return;
    const action = confirmation;
    void run(async () => {
      setConfirmation(undefined);
      if (action.kind === 'replace') {
        await upload(action.account, action.etag);
      } else {
        const reply = await write({ kind: 'removeWebDav', account: action.account });
        if (mounted.current && reply?.kind === 'webDavAccount') {
          setUpdated(null);
          setNotice('WebDAV 设置已移除');
        }
      }
    });
  }

  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>WebDAV</PageTitle>
      <div className="ios-stack">
        {account === undefined ? (
          <p className={read.kind === 'error' ? 'text-error' : 'ios-detail'} role={read.kind === 'error' ? 'alert' : 'status'}>
            {read.kind === 'error' ? errorMessage(read.error) : enabled ? '正在读取设置' : '宿主暂不可用'}
          </p>
        ) : (
          <IosGroupedSection title="连接设置">
            <form className="ios-stack p-4" key={account?.id ?? 'new'} onSubmit={save}>
              <fieldset className="ios-stack min-w-0" disabled={!enabled || pending}>
                <label className="grid gap-1"><span>WebDAV 地址</span>
                  <input className="ios-field" name="baseUrl" type="url" placeholder="https://dav.example.com/" required defaultValue={account?.baseUrl} />
                </label>
                <label className="grid gap-1"><span>备份文件名</span>
                  <input className="ios-field" name="fileName" required defaultValue={account?.fileName ?? 'backup.zip'} />
                </label>
                <label className="grid gap-1"><span>用户名</span>
                  <input className="ios-field" name="username" autoComplete="username" defaultValue={account?.username} />
                </label>
                <label className="grid gap-1"><span>密码</span>
                  <input className="ios-field" name="password" type="password" autoComplete="new-password"
                    placeholder={account?.hasPassword ? '已保存' : undefined} />
                </label>
                {account?.hasPassword && <label className="flex items-center gap-2">
                  <input name="clearPassword" type="checkbox" />清除已保存的密码
                </label>}
                <p className="ios-detail">使用 HTTPS 可加密传输账号和备份。</p>
                <Button type="submit">保存 WebDAV 设置</Button>
              </fieldset>
            </form>
          </IosGroupedSection>
        )}
        {account && <IosGroupedSection title="备份与恢复">
          <div className="ios-stack p-4">
            <Button variant="outline" disabled={!enabled || pending} onClick={() => check(false)}>检查连接</Button>
            <Button disabled={!enabled || pending} onClick={() => check(true)}>上传备份</Button>
            <Button variant="plain" disabled={!enabled || pending}
              onClick={() => setConfirmation({ kind: 'remove', account: account.id })}>移除 WebDAV 设置</Button>
          </div>
          {enabled && !pending && <IosGroupLink to="/settings/webdav?restore=1" label="从 WebDAV 恢复" />}
        </IosGroupedSection>}
        {notice && <p role="status">{notice}</p>}
        {receipt && <div className="ios-stack">
          <p role="status">备份已上传，包含 {receipt.writtenProfiles} 个配置。</p>
          {!!receipt.issues?.length && <ul className="list-disc space-y-1 ps-5 ios-detail">
            {receipt.issues.map((issue, index) => (
              <li key={index}>{exportIssueMessage(issue, issue.profile_id ? profileLabels.get(issue.profile_id) : undefined)}</li>
            ))}
          </ul>}
        </div>}
        {error && <p role="alert" className="text-error">{error}</p>}
        {(error || read.kind === 'error') && enabled && !pending && (
          <Button variant="outline" onClick={() => {
            setUpdated(undefined);
            setError(undefined);
            setRefresh((value) => value + 1);
          }}>重新读取</Button>
        )}
      </div>
      {confirmation && <IosSheet title={confirmation.kind === 'replace' ? '替换远端备份' : '移除 WebDAV 设置'}
        onClose={() => setConfirmation(undefined)}>
        <div className="ios-stack">
          <p>{confirmation.kind === 'replace' ? '将以本机生成的 ZIP 替换当前远端文件。'
            : '移除本机保存的 WebDAV 地址、账号和密码。'}</p>
          <div className="flex justify-end gap-2">
            <Button variant="plain" onClick={() => setConfirmation(undefined)}>取消</Button>
            <Button onClick={confirm}>{confirmation.kind === 'replace' ? '确认替换' : '确认移除'}</Button>
          </div>
        </div>
      </IosSheet>}
    </>
  );
}
