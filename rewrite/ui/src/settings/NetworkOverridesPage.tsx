import { useState, type FormEvent } from 'react';
import { Link, useSearchParams } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { ActiveConfig, ApplyReceipt, SessionId, SettingsOverrides } from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupedSection, IosGroupLink } from '../components/ui/ios-grouped';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { useSettingsView } from './SettingsControls';

type Draft = { port: string; ipv6: string; servers: string; bootstrapServers: string; hosts: string };
const fields = ['port', 'ipv6', 'servers', 'bootstrapServers', 'hosts'] as const;

function readDraft(overrides: SettingsOverrides | null | undefined): Draft {
  return {
    port: overrides?.mixedPort?.toString() ?? '',
    ipv6: overrides?.ipv6 == null ? '' : overrides.ipv6 ? 'on' : 'off',
    servers: overrides?.dns?.servers.join('\n') ?? '',
    bootstrapServers: overrides?.dns?.bootstrapServers?.join('\n') ?? '',
    hosts: overrides?.dns?.hosts.map(({ domain, addresses }) => [domain, ...addresses].join(' ')).join('\n') ?? '',
  };
}

function lines(text: string) {
  return text.split(/\r?\n/).map((entry) => entry.trim()).filter(Boolean);
}

export function NetworkOverridesPage({ client, session, enabled, config }: {
  client: AppClient; session: SessionId | null; enabled: boolean; config?: ActiveConfig | undefined;
}) {
  const view = useSettingsView(client, session, enabled);
  const [params] = useSearchParams();
  const [edits, setEdits] = useState<Partial<Draft>>(() => {
    const port = params.get('port');
    return port && /^[0-9]{1,5}$/.test(port) && +port >= 1 && +port <= 65535 ? { port } : {};
  });
  const [saved, setSaved] = useState<ApplyReceipt>();
  const stored = readDraft(view.settings?.network.overrides);
  const draft = { ...stored, ...edits };
  const dirty = fields.some((field) => draft[field] !== stored[field]);
  const validPort = !draft.port || (/^[0-9]{1,5}$/.test(draft.port) && +draft.port >= 1 && +draft.port <= 65535);
  const servers = lines(draft.servers);
  const bootstrapServers = lines(draft.bootstrapServers);
  const hosts = lines(draft.hosts).map((line) => {
    const [domain = '', ...addresses] = line.split(/\s+/);
    return { domain, addresses };
  });
  const validHosts = hosts.every(({ addresses }) => addresses.length > 0);
  const waitingForRead = !!(saved && view.settings && BigInt(view.settings.revision) < BigInt(saved.savedRevision));
  const pendingApply = !!config?.savedRevision
    && config.savedRevision !== (config.runningRevision ?? config.latestApply?.savedRevision);

  function edit(field: keyof Draft, value: string) {
    setEdits((current) => ({ ...current, [field]: value }));
    setSaved(undefined);
    view.clearError();
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!dirty || !validPort || !validHosts || view.pending || waitingForRead) return;
    const overrides: SettingsOverrides = {
      ...(draft.port ? { mixedPort: Number(draft.port) } : {}),
      ...(draft.ipv6 ? { ipv6: draft.ipv6 === 'on' } : {}),
      ...(servers.length || bootstrapServers.length || hosts.length ? { dns: { servers, bootstrapServers, hosts } } : {}),
    };
    const receipt = await view.save({ network: { overrides } });
    if (!receipt) return;
    setSaved(receipt);
    setEdits({});
  }

  return (
    <>
      <PageTitle back={{ to: '/settings', label: '设置' }}>网络覆写</PageTitle>
      <div className="ios-stack">
        {view.settings ? (
          <form className="ios-stack" onSubmit={(event) => void save(event)}>
            <fieldset className="ios-stack min-w-0" disabled={!enabled || view.pending || waitingForRead}>
              <IosGroupedSection title="代理入站">
                <div className="ios-stack p-4">
                  <label className="grid gap-1">
                    <span>混合端口</span>
                    <input className="ios-field tabular-nums" value={draft.port} placeholder="跟随配置"
                      inputMode="numeric" aria-invalid={!validPort}
                      onChange={(event) => edit('port', event.target.value)} />
                  </label>
                  {!validPort && <p className="ios-detail text-error">请输入 1 至 65535 之间的端口号。</p>}
                  <label className="grid gap-1">
                    <span>IPv6</span>
                    <select className="ios-field" value={draft.ipv6} onChange={(event) => edit('ipv6', event.target.value)}>
                      <option value="">跟随配置</option>
                      <option value="on">开启</option>
                      <option value="off">关闭</option>
                    </select>
                  </label>
                </div>
              </IosGroupedSection>
              <IosGroupedSection title="DNS 覆写">
                <div className="ios-stack p-4">
                  <label className="grid gap-1">
                    <span>上游 DNS</span>
                    <textarea className="ios-field" value={draft.servers} rows={3} placeholder="跟随配置"
                      spellCheck={false} aria-describedby="dns-upstream-hint"
                      onChange={(event) => edit('servers', event.target.value)} />
                  </label>
                  <p id="dns-upstream-hint" className="ios-detail">每行一个地址。留空使用配置中的上游。</p>
                  <label className="grid gap-1">
                    <span>引导 DNS</span>
                    <textarea className="ios-field" value={draft.bootstrapServers} rows={2} placeholder="跟随配置"
                      spellCheck={false} aria-describedby="dns-bootstrap-hint"
                      onChange={(event) => edit('bootstrapServers', event.target.value)} />
                  </label>
                  <p id="dns-bootstrap-hint" className="ios-detail">用于解析 DNS 服务器的域名。每行填写一个 IP 地址。</p>
                  <label className="grid gap-1">
                    <span>Hosts</span>
                    <textarea className="ios-field" value={draft.hosts} rows={3} placeholder="example.test 192.0.2.10"
                      spellCheck={false} aria-invalid={!validHosts} aria-describedby="dns-hosts-hint"
                      onChange={(event) => edit('hosts', event.target.value)} />
                  </label>
                  <p id="dns-hosts-hint" className={validHosts ? 'ios-detail' : 'ios-detail text-error'}>
                    每行填写一个域名和至少一个 IP 地址，用空格分隔。
                  </p>
                </div>
              </IosGroupedSection>
              <div className="flex flex-wrap justify-end gap-2">
                <Button variant="outline" disabled={!dirty} onClick={() => {
                  setEdits({});
                  view.clearError();
                }}>撤销编辑</Button>
                <Button type="submit" disabled={!dirty || !validPort || !validHosts}>
                  {view.pending ? '正在保存' : '保存草稿'}
                </Button>
              </div>
            </fieldset>
            {view.error && <p className="text-error" role="alert">{view.error}</p>}
            {saved && <p className="ios-detail" role="status">{saved.effect === 'draftOnly' ? '已保存草稿' : '已保存'}</p>}
            <p className="ios-detail">网络覆写随配置应用生效。改变系统代理正在使用的端口时，请先断开连接。</p>
            {(saved?.effect === 'draftOnly' || pendingApply) && (
              <Button variant="outline" asChild><Link to="/profiles">前往配置应用</Link></Button>
            )}
          </form>
        ) : view.read.kind === 'error' ? (
          <div className="ios-stack">
            <p className="text-error" role="alert">{errorMessage(view.read.error)}</p>
            <Button variant="outline" onClick={view.reload}>重新读取</Button>
          </div>
        ) : <p className="ios-detail" role="status">{enabled ? '正在读取网络设置' : '暂无法读取网络设置'}</p>}
        <IosGroupedSection><IosGroupLink to="/records?feed=dns" label="DNS 记录" /></IosGroupedSection>
      </div>
    </>
  );
}
