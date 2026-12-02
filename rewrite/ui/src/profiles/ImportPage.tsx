import { FileUp, Image as ImageIcon, ScanLine } from 'lucide-react';
import { useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { Link } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ImportItem, ImportResult, NativeAction, RequestId } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { profileSourceError } from '../shell/errors';

const subscriptionLink = /^(?:https?|ftp|clash|clashmeta|flclash):\/\/\S+$/i;
const shareLink = /^(?:hysteria2?(?:\+realm)?|hy2(?:\+realm)?|tuic|trojan|vless|vmess|ssr?|socks(?:5h?)?|anytls|mierus):\/\/.+/i;

function importItems(text: string): ImportItem[] {
  const lines = text.trim().split(/\r?\n/).map((line) => line.trim())
    .filter((line) => line && !line.startsWith('#'));
  const links = [...new Set(lines.flatMap((line) => shareLink.test(line) ? [line] : line.split(/\s+/)))];
  if (!links.length || !links.every((link) => subscriptionLink.test(link) || shareLink.test(link))) {
    return [{ kind: 'text', content: text }];
  }
  const shared = links.filter((link) => shareLink.test(link));
  return links.flatMap((url): ImportItem[] => {
    if (!shareLink.test(url)) return [{ kind: 'url', url }];
    return url === shared[0] ? [{ kind: 'text', content: shared.join('\n') }] : [];
  });
}

function importError(error: unknown, pastedIdentity: boolean) {
  if (isAppError(error)) {
    if (error.field === 'label') return '请输入有效的订阅名称。';
    if (error.field === 'ageIdentity') return '请输入有效的 age 私钥，或清空后选择身份文件。';
    if (error.field === 'qrImage') return '无法读取二维码。请选择含有一条订阅二维码的 PNG、JPEG、BMP 或 WebP 图片。';
    if (pastedIdentity && error.field === 'ageCredential' && error.code === 'permission_denied') {
      return '请检查粘贴的 age 私钥是否与此订阅匹配，更正后重试。';
    }
  }
  return profileSourceError(error);
}

export function ImportPage({
  client, enabled, canScanQr, canReadQrImage,
}: { client: AppClient; enabled: boolean; canScanQr: boolean; canReadQrImage: boolean }) {
  const [text, setText] = useState('');
  const [label, setLabel] = useState('');
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const mounted = useRef(false);
  const requestScope = useRef(0);
  const identityInput = useRef<HTMLInputElement>(null);
  const [status, setStatus] = useState<{
    results?: ImportResult[];
    error?: string;
    pastedIdentity?: boolean;
    retry?: { requestId: RequestId; items: ImportItem[] };
  }>();

  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useLayoutEffect(() => () => { requestScope.current++; }, [enabled]);

  async function add(choose: () => Promise<ImportItem[]>, requestId = newRequestId()) {
    if (!enabled || busy.current) return;
    const scope = requestScope.current;
    const path = window.location.pathname;
    const current = () => scope === requestScope.current && window.location.pathname === path;
    busy.current = true;
    setPending(true);
    setStatus(undefined);
    const ageIdentity = identityInput.current?.value.trim();
    let retry;
    try {
      const items = await choose();
      if (!items.length || !current()) return;
      if (ageIdentity && items.length !== 1) {
        setStatus({ error: '填写 age 私钥时一次只能导入一份配置。' });
        return;
      }
      const customLabel = label.trim();
      if (customLabel && items.length !== 1) {
        setStatus({ error: '填写订阅名称时一次只能导入一份配置。' });
        return;
      }
      retry = { requestId, items };
      const result = await client.write({
        requestId,
        action: { kind: 'profiles', action: {
          kind: 'import', items, ...(customLabel && { label: customLabel }), ...(ageIdentity && { ageIdentity }),
        } },
      });
      if (current() && result.kind === 'profiles' && result.reply.kind === 'import') {
        const { results } = result.reply;
        const failed = results.some((entry) => entry.kind === 'failed');
        setStatus({ results, pastedIdentity: Boolean(ageIdentity), ...(failed && { retry }) });
        if (!failed) {
          setText('');
          setLabel('');
          if (identityInput.current) identityInput.current.value = '';
        }
      }
    } catch (reason) {
      if (current()) setStatus({ error: importError(reason, Boolean(ageIdentity)), ...(retry && { retry }) });
    } finally {
      busy.current = false;
      if (mounted.current) setPending(false);
    }
  }

  async function fromNative(kind: 'selectFile' | 'scanQr' | 'scanQrImage'): Promise<ImportItem[]> {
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
              onChange={(event) => { setText(event.target.value); setStatus(undefined); }} disabled={!enabled || pending}
              spellCheck={false} autoComplete="off"
            />
          </label>
          <label className="block space-y-2">
            <span className="ios-detail">订阅名称（可选）</span>
            <input
              className="ios-field" value={label} maxLength={128} disabled={!enabled || pending}
              placeholder="留空时自动读取配置名称"
              onChange={(event) => { setLabel(event.target.value); setStatus(undefined); }}
            />
          </label>
          <label className="block space-y-2">
            <span className="ios-detail">age 私钥（可选）</span>
            <input
              ref={identityInput} type="password" className="ios-field" autoComplete="off"
              spellCheck={false} disabled={!enabled || pending} aria-describedby="age-identity-help"
            />
          </label>
          <p id="age-identity-help" className="ios-detail">留空时，加密订阅会提示选择 age 身份文件。</p>
          <Button type="submit" disabled={!enabled || pending || !text.trim()}>{pending ? '正在导入' : '导入'}</Button>
        </form>
        <div className="flex flex-wrap gap-1">
          <Button variant="plain" disabled={!enabled || pending} onClick={() => void add(() => fromNative('selectFile'))}>
            <FileUp className="size-4 shrink-0" aria-hidden="true" />选择文件
          </Button>
          {canReadQrImage && <Button variant="plain" disabled={!enabled || pending} onClick={() => void add(() => fromNative('scanQrImage'))}>
            <ImageIcon className="size-4 shrink-0" aria-hidden="true" />从二维码图片导入
          </Button>}
          {canScanQr && <Button variant="plain" disabled={!enabled || pending} onClick={() => void add(() => fromNative('scanQr'))}>
            <ScanLine className="size-4 shrink-0" aria-hidden="true" />扫描二维码
          </Button>}
          <Button asChild variant="plain"><Link to="/profiles/import/local-proxy">本地代理</Link></Button>
          <Button asChild variant="plain"><Link to="/profiles/import/custom">自定义配置</Link></Button>
        </div>
        {!enabled && <p className="ios-detail">已断开宿主连接</p>}
        {status && (
          <div className="space-y-1">
            {status.error && <p className="text-error" role="alert">{status.error}</p>}
            {status.results?.map((entry, index) => entry.kind === 'failed'
              ? <p key={index} role="alert" className="text-error">第 {index + 1} 项：{importError(entry.error, Boolean(status.pastedIdentity))}</p>
              : <p key={index} role="status">第 {index + 1} 项：配置已可用</p>)}
            {status.retry && <Button disabled={!enabled || pending} onClick={() => {
              const retry = status.retry;
              if (retry) void add(async () => retry.items, retry.requestId);
            }}>重试失败项</Button>}
            {status.results?.some((entry) => entry.kind === 'imported') &&
              <Button asChild variant="outline"><Link to="/profiles">查看配置</Link></Button>}
          </div>
        )}
      </Card>
    </>
  );
}
