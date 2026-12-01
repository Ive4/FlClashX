import { FileUp, ScanLine } from 'lucide-react';
import { useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { Link } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ImportItem, NativeAction } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';

function importItems(text: string): ImportItem[] {
  const lines = text.trim().split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  return lines.every((line) => /^https?:\/\//i.test(line))
    ? lines.map((url) => ({ kind: 'url', url }))
    : [{ kind: 'text', content: text }];
}

export function ImportPage({
  client, enabled, canScanQr,
}: { client: AppClient; enabled: boolean; canScanQr: boolean }) {
  const [text, setText] = useState('');
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const mounted = useRef(false);
  const requestScope = useRef(0);
  const [status, setStatus] = useState<{ imported: number; errors: string[] }>();

  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useLayoutEffect(() => () => { requestScope.current++; }, [enabled]);

  async function add(choose: () => Promise<ImportItem[]>) {
    if (!enabled || busy.current) return;
    const scope = requestScope.current;
    const path = window.location.pathname;
    const current = () => scope === requestScope.current && window.location.pathname === path;
    busy.current = true;
    setPending(true);
    setStatus(undefined);
    try {
      const items = await choose();
      if (!items.length || !current()) return;
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: { kind: 'import', items } },
      });
      if (current() && result.kind === 'profiles' && result.reply.kind === 'import') {
        const errors = result.reply.results.flatMap((entry) => entry.kind === 'failed' ? [errorMessage(entry.error)] : []);
        setStatus({ imported: result.reply.results.length - errors.length, errors });
        if (!errors.length) setText('');
      }
    } catch (reason) {
      if (current()) setStatus({ imported: 0, errors: [errorMessage(reason)] });
    } finally {
      busy.current = false;
      if (mounted.current) setPending(false);
    }
  }

  async function fromNative(kind: 'selectFile' | 'scanQr'): Promise<ImportItem[]> {
    const action: NativeAction = { kind };
    const result = await client.write({ requestId: newRequestId(), action: { kind: 'native', action } });
    if (result.kind !== 'native') return [];
    if (result.reply.kind === 'file' && result.reply.grant) return [{ kind: 'file', grant: result.reply.grant }];
    if (result.reply.kind === 'qr' && result.reply.content) return importItems(result.reply.content);
    return [];
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (text.trim()) void add(async () => importItems(text));
  }

  return (
    <>
      <PageTitle back={{ to: '/profiles', label: '配置' }}>添加订阅</PageTitle>
      <Card className="space-y-3 p-4">
        <form className="space-y-3" onSubmit={submit}>
          <label className="block space-y-2">
            <span className="ios-detail">订阅链接或配置内容</span>
            <textarea
              className="ios-field resize-y" rows={5} value={text}
              onChange={(event) => setText(event.target.value)} disabled={!enabled || pending}
              spellCheck={false} autoComplete="off"
            />
          </label>
          <Button type="submit" disabled={!enabled || pending || !text.trim()}>{pending ? '正在导入' : '导入'}</Button>
        </form>
        <div className="flex flex-wrap gap-1">
          <Button variant="plain" disabled={!enabled || pending} onClick={() => void add(() => fromNative('selectFile'))}>
            <FileUp className="size-4 shrink-0" aria-hidden="true" />选择文件
          </Button>
          {canScanQr && <Button variant="plain" disabled={!enabled || pending} onClick={() => void add(() => fromNative('scanQr'))}>
            <ScanLine className="size-4 shrink-0" aria-hidden="true" />扫描二维码
          </Button>}
        </div>
        {!enabled && <p className="ios-detail">已断开宿主连接</p>}
        {status && (
          <div className="space-y-1">
            {!!status.imported && <p role="status">已导入 <span className="tabular-nums">{status.imported}</span> 项</p>}
            {[...new Set(status.errors)].map((error) => <p className="text-error" role="alert" key={error}>{error}</p>)}
            {!!status.imported && <Button asChild variant="outline"><Link to="/profiles">查看配置</Link></Button>}
          </div>
        )}
      </Card>
    </>
  );
}
