import { useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  BackupAction, CloudAccountId, ReadRequest, SessionId, SnippetAccount, SnippetBackup,
  SnippetProvider, SnippetUploadReceipt,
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
import { SnippetBrowserAuthorization } from './SnippetBrowserAuthorization';

const requests = {
  github: { kind: 'settings', query: { kind: 'snippetAccount', provider: 'github' } },
  gitee: { kind: 'settings', query: { kind: 'snippetAccount', provider: 'gitee' } },
} satisfies Record<SnippetProvider, ReadRequest>;

type Backups = { account: CloudAccountId; items: SnippetBackup[] };
type Confirmation = { kind: 'merge' | 'replace'; backup: SnippetBackup } | { kind: 'disconnect' };

export function SnippetBackupPage({ client, enabled, session, onThemeSaved, provider }: {
  client: AppClient; enabled: boolean; session: SessionId | null; onThemeSaved: () => void; provider: SnippetProvider;
}) {
  const label = provider === 'github' ? 'GitHub' : 'Gitee';
  const [params] = useSearchParams();
  const [updated, setUpdated] = useState<SnippetAccount | null>();
  const [refreshAccount, setRefreshAccount] = useState(0);
  const [refreshBackups, setRefreshBackups] = useState(0);
  const [backups, setBackups] = useState<Backups>();
  const [listError, setListError] = useState('');
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  const [receipt, setReceipt] = useState<SnippetUploadReceipt>();
  const [selectedId, setSelectedId] = useState('');
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const busy = useRef(false);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const read = useAppRead(client, requests[provider], session, { enabled, refresh: refreshAccount });
  const stored = read.kind === 'success' && read.reply.kind === 'snippetAccount' ? read.reply.account : undefined;
  const browserAuthorization = read.kind === 'success' && read.reply.kind === 'snippetAccount'
    && read.reply.browserAuthorization === true;
  const account = updated === undefined ? stored : updated;
  const accountId = account?.id;
  const current = backups?.account === accountId ? backups : undefined;
  const selected = current?.items.find(({ id }) => id === selectedId);
  const restore = current?.items.find(({ id }) => id === params.get('restore'));
  const profiles = useAppRead(client, profileListRequest, session, { enabled: enabled && !!receipt?.issues.length });
  const profileLabels = new Map(profiles.kind === 'success' && profiles.reply.kind === 'profiles'
    && profiles.reply.reply.kind === 'list'
    ? profiles.reply.reply.list.profiles.map(({ id, label }) => [id, label]) : []);

  useEffect(() => {
    if (!enabled || !accountId) return;
    let active = true;
    void client.write({ requestId: newRequestId(), action: { kind: 'backup', action: {
      kind: 'listSnippets', account: accountId,
    } } }).then((result) => {
      if (active && result.kind === 'backup' && result.reply.kind === 'snippets') {
        setBackups({ account: accountId, items: result.reply.backups });
        setListError('');
      }
    }).catch((reason: unknown) => { if (active) setListError(errorMessage(reason)); });
    return () => { active = false; };
  }, [client, accountId, enabled, refreshBackups]);

  async function write(action: BackupAction) {
    const reply = await client.write({ requestId: newRequestId(), action: { kind: 'backup', action } });
    return reply.kind === 'backup' ? reply.reply : undefined;
  }

  async function run(operation: () => Promise<void>) {
    if (!enabled || busy.current) return;
    busy.current = true;
    setPending(true);
    setError('');
    setReceipt(undefined);
    try {
      await operation();
    } catch (reason) {
      if (mounted.current) setError(errorMessage(reason));
    } finally {
      busy.current = false;
      if (mounted.current) setPending(false);
    }
  }

  const linked = useCallback((account: SnippetAccount | null) => {
    setUpdated(account);
    setSelectedId('');
    setListError('');
    setPassword('');
  }, []);

  function connect(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const token = String(new FormData(form).get('token') ?? '').trim();
    if (!token) return;
    form.reset();
    void run(async () => {
      const reply = await write({ kind: 'connectSnippet', provider, expected: accountId ?? null, token });
      if (mounted.current && reply?.kind === 'snippetAccount') {
        linked(reply.account);
      }
    });
  }

  async function upload(target: SnippetBackup | null, merge = false) {
    if (!accountId || !password) return;
    const secret = password;
    setPassword('');
    const reply = await write({ kind: 'uploadSnippet', account: accountId, target, password: secret, ...(merge ? { merge } : {}) });
    if (mounted.current && reply?.kind === 'snippetUploaded') {
      const uploaded = reply.receipt.backup;
      setReceipt(reply.receipt);
      setBackups((previous) => ({
        account: accountId, items: [uploaded, ...(previous?.account === accountId
          ? previous.items.filter(({ id }) => id !== uploaded.id) : [])],
      }));
      setSelectedId(uploaded.id);
      setRefreshBackups((value) => value + 1);
    }
  }

  function confirm() {
    const choice = confirmation;
    if (!choice || !accountId) return;
    setConfirmation(undefined);
    void run(async () => {
      if (choice.kind !== 'disconnect') {
        await upload(choice.backup, choice.kind === 'merge');
      } else {
        const reply = await write({ kind: 'disconnectSnippet', provider, account: accountId });
        if (mounted.current && reply?.kind === 'snippetAccount') {
          setUpdated(null);
          setBackups(undefined);
          setSelectedId('');
          setListError('');
          setPassword('');
        }
      }
    });
  }

  if (restore && accountId) {
    return <LegacyRestorePage key={`${accountId}/${restore.id}`} client={client} enabled={enabled}
      onThemeSaved={onThemeSaved} snippet={{ account: accountId, backup: restore, provider }} />;
  }

  const canModify = enabled && !pending;
  const passwordLength = [...password].length;
  const canUpload = canModify && passwordLength >= 12 && passwordLength <= 1024;
  return <>
    <PageTitle back={{ to: '/settings', label: '设置' }}>{label}</PageTitle>
    <div className="ios-stack">
      {account === undefined ? (
        <div className="ios-stack">
          <p role={read.kind === 'error' ? 'alert' : 'status'}>
            {read.kind === 'error' ? errorMessage(read.error) : enabled ? '正在读取账号' : '宿主暂不可用'}
          </p>
          {read.kind === 'error' && <Button variant="outline" onClick={() => setRefreshAccount((value) => value + 1)}>
            重新读取
          </Button>}
        </div>
      ) : (
        <IosGroupedSection title="连接设置">
          <form className="ios-stack p-4" key={accountId ?? 'new'} onSubmit={connect}>
            {account && <p role="status">已连接 {account.login}</p>}
            <label className="grid gap-1">个人访问令牌
              <input className="ios-field" name="token" type="password" autoComplete="off" required maxLength={4096}
                disabled={!canModify} />
            </label>
            <Button type="submit" disabled={!canModify}>{account ? '更换令牌' : `连接 ${label}`}</Button>
            {account && <Button type="button" variant="plain" disabled={!canModify}
              onClick={() => setConfirmation({ kind: 'disconnect' })}>退出登录</Button>}
          </form>
          {browserAuthorization && <SnippetBrowserAuthorization
            client={client} provider={provider} expected={accountId ?? null} enabled={canModify} onLinked={linked}
          />}
        </IosGroupedSection>
      )}
      {account && <IosGroupedSection title="备份与恢复">
        <div className="ios-stack p-4">
          {listError && <p role="alert" className="text-error">{listError}</p>}
          {!current && !listError && <p role="status" className="ios-detail">正在读取备份</p>}
          {current?.items.length === 0 && <p role="status" className="ios-detail">暂无备份</p>}
          {!!current?.items.length && (
            <label className="grid gap-1">远端备份
              <select className="ios-field" value={selected?.id ?? ''} disabled={!canModify}
                onChange={(event) => setSelectedId(event.currentTarget.value)}>
                <option value="">选择备份</option>
                {current.items.map((backup) => (
                  <option key={backup.id} value={backup.id}>{new Date(backup.updatedAt).toLocaleString()} · {backup.id}</option>
                ))}
              </select>
            </label>
          )}
          <Button variant="outline" disabled={!canModify} onClick={() => {
            setListError('');
            setRefreshBackups((value) => value + 1);
          }}>刷新备份列表</Button>
          <label className="grid gap-1">备份密码
            <input className="ios-field" type="password" autoComplete="new-password" maxLength={2048}
              value={password} disabled={!canModify} onChange={(event) => setPassword(event.currentTarget.value)} />
          </label>
          <p className="ios-detail">请保管备份密码，至少 12 个字符。恢复时需输入同一密码。</p>
          <Button disabled={!canUpload} onClick={() => void run(() => upload(null))}>创建私有备份</Button>
          {selected && <>
            <Button variant="outline" disabled={!canUpload}
              onClick={() => setConfirmation({ kind: 'merge', backup: selected })}>合并到选中备份</Button>
            <Button variant="outline" disabled={!canUpload}
              onClick={() => setConfirmation({ kind: 'replace', backup: selected })}>替换选中备份</Button>
          </>}
        </div>
        {selected && canModify && (
          <IosGroupLink to={`/settings/${provider}?restore=${encodeURIComponent(selected.id)}`} label="恢复选中备份" />
        )}
      </IosGroupedSection>}
      {receipt && <div className="ios-stack">
        <p role="status">备份已上传，包含 {receipt.writtenProfiles} 个配置。</p>
        {!!receipt.issues.length && (
          <ul className="list-disc space-y-1 ps-5 ios-detail">
            {receipt.issues.map((issue, index) => (
              <li key={index}>{exportIssueMessage(issue, issue.profile_id ? profileLabels.get(issue.profile_id) : undefined)}</li>
            ))}
          </ul>
        )}
      </div>}
      {error && <p role="alert" className="text-error">{error}</p>}
    </div>
    {confirmation && (
      <IosSheet title={{ merge: '合并到远端备份', replace: '替换远端备份', disconnect: '退出登录' }[confirmation.kind]}
        onClose={() => setConfirmation(undefined)}>
        <div className="ios-stack">
          <p>{{
            merge: '请使用此备份的原密码。合并会保留云端独有的配置，相同 ID 以本机为准。',
            replace: '将用本机生成的加密备份替换选中的远端文件。',
            disconnect: '将从本机移除此账号的访问令牌。',
          }[confirmation.kind]}</p>
          <div className="flex justify-end gap-2">
            <Button variant="plain" onClick={() => setConfirmation(undefined)}>取消</Button>
            <Button onClick={confirm}>{{ merge: '确认合并', replace: '确认替换', disconnect: '确认退出' }[confirmation.kind]}</Button>
          </div>
        </div>
      </IosSheet>
    )}
  </>;
}
