import { useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { useNavigate } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileAction } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { profileSourceError } from '../shell/errors';
import { wellFormedProfileText } from './profile-edit';

function creationError(error: unknown) {
  if (isAppError(error)) {
    if (error.field === 'label') return '请输入有效的配置名称。';
    if (error.field === 'address') return '请输入有效的 HTTP、HTTPS 或 SOCKS5 代理地址。';
    if (error.field === 'content') return '请检查 YAML 配置内容。';
  }
  return profileSourceError(error);
}

export function CreateProfilePage({ client, enabled, kind }: {
  client: AppClient; enabled: boolean; kind: 'localProxy' | 'custom';
}) {
  const navigate = useNavigate();
  const ready = useRef(false);
  const busy = useRef(false);
  const generation = useRef(0);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const local = kind === 'localProxy';

  useLayoutEffect(() => {
    ready.current = true;
    return () => { ready.current = false; };
  }, []);
  useLayoutEffect(() => () => { generation.current++; }, [client, enabled, kind]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!enabled || busy.current) return;
    const values = new FormData(event.currentTarget);
    const label = String(values.get('label') ?? '').trim();
    if (!label) {
      setError('请输入配置名称。');
      return;
    }
    const username = String(values.get('username') ?? '');
    const password = String(values.get('password') ?? '');
    const content = String(values.get('content') ?? '');
    const action: ProfileAction = local ? {
      kind: 'importLocalProxy', label, address: String(values.get('address') ?? '').trim(),
      ...(username && { username }), ...(password && { password }),
    } : {
      kind: 'import', label,
      items: [{ kind: 'draft', draft: { label, format: 'yaml', content: wellFormedProfileText(content), resources: [] } }],
    };
    const scope = generation.current;
    const path = window.location.pathname;
    const current = () => scope === generation.current && window.location.pathname === path;
    busy.current = true;
    setPending(true);
    setError(undefined);
    try {
      const reply = await client.write({ requestId: newRequestId(), action: { kind: 'profiles', action } });
      if (!current() || reply.kind !== 'profiles' || reply.reply.kind !== 'import') return;
      const result = reply.reply.results[0];
      if (result?.kind === 'failed') setError(creationError(result.error));
      if (result?.kind === 'imported') navigate('/profiles');
    } catch (reason) {
      if (current()) setError(creationError(reason));
    } finally {
      busy.current = false;
      if (ready.current) setPending(false);
    }
  }

  return (
    <>
      <PageTitle back={{ to: '/profiles/import', label: '添加订阅' }}>{local ? '本地代理' : '自定义配置'}</PageTitle>
      <Card className="space-y-3 p-4">
        <form className="space-y-3" onSubmit={submit}>
          <fieldset className="space-y-3" disabled={!enabled || pending}>
            <label className="block space-y-2">
              <span className="ios-detail">配置名称</span>
              <input className="ios-field" name="label" maxLength={128} required />
            </label>
            {local ? <>
              <label className="block space-y-2">
                <span className="ios-detail">代理地址</span>
                <input className="ios-field" name="address" placeholder="http://127.0.0.1:7899" required spellCheck={false} />
              </label>
              <label className="block space-y-2">
                <span className="ios-detail">用户名（可选）</span>
                <input className="ios-field" name="username" autoComplete="off" spellCheck={false} />
              </label>
              <label className="block space-y-2">
                <span className="ios-detail">密码（可选）</span>
                <input type="password" className="ios-field" name="password" autoComplete="off" />
              </label>
            </> : <label className="block space-y-2">
              <span className="ios-detail">YAML 配置（可选）</span>
              <textarea className="ios-field resize-y" name="content" rows={8} spellCheck={false} />
            </label>}
            <Button type="submit">{pending ? '正在保存' : '保存配置'}</Button>
          </fieldset>
        </form>
        {error && <p className="text-error" role="alert">{error}</p>}
        {!enabled && <p className="ios-detail">已断开宿主连接</p>}
      </Card>
    </>
  );
}
