import { Activity, ArchiveRestore, CircleHelp, FileClock, Filter, Moon, Network, Route, Settings2, Workflow } from 'lucide-react';
import { memo, useEffect, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type { AppSnapshot, ApplyReceipt, Mode, SessionId, Theme } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink, IosGroupTile } from '../components/ui/ios-grouped';
import { modeLabels } from '../home/connection-state';
import { PageTitle } from '../shell/AppShell';
import { ModeTile, ReconnectSheet, TunTile, useSettingsView } from './SettingsControls';

const appearanceOptions: ReadonlyArray<{ value: Theme; label: string }> = [
  { value: 'system', label: '跟随系统' },
  { value: 'light', label: '浅色' },
  { value: 'dark', label: '深色' },
];

function setAppearance(theme: Theme) {
  const root = document.documentElement;
  if (theme === 'system') delete root.dataset.theme;
  else root.dataset.theme = theme;
}

export const HostAppearance = memo(function HostAppearance({
  client, session, enabled, refresh,
}: { client: AppClient; session: SessionId | null; enabled: boolean; refresh: number }) {
  const { settings } = useSettingsView(client, session, enabled, refresh);
  const theme = settings ? settings.appearance.theme ?? 'system' : undefined;
  useEffect(() => {
    if (theme) setAppearance(theme);
  }, [theme]);
  return null;
});

export const SettingsPage = memo(function SettingsPage({ mode }: { mode: Mode | undefined }) {
  return (
    <>
      <PageTitle>设置</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="连接与代理">
          <IosGroupLink to="/settings/connection" icon={Network} label="连接控制" detail="出站模式、TUN" />
          <IosGroupLink to="/settings/appearance" icon={Moon} label="外观" />
        </IosGroupedSection>
        <IosGroupedSection title="分流与规则">
          <IosGroupLink to="/settings/rules" icon={Route} label="应用与分流" detail={mode ? modeLabels[mode] : undefined} />
        </IosGroupedSection>
        <IosGroupedSection title="数据恢复">
          <IosGroupLink to="/settings/legacy-restore" icon={ArchiveRestore} label="恢复旧版加密订阅" />
        </IosGroupedSection>
        <IosGroupedSection title="日志与诊断">
          <IosGroupLink to="/records" icon={FileClock} label="连接记录" />
          <IosGroupLink to="/records?feed=logs" icon={Filter} label="日志与 DNS" />
          <IosGroupLink to="/home/connection" icon={Activity} label="连接诊断" />
          <IosGroupLink to="/settings/update" icon={Settings2} label="检查更新" />
          <IosGroupLink to="/settings/about" icon={CircleHelp} label="关于和免责声明" />
        </IosGroupedSection>
      </div>
    </>
  );
});

const back = { to: '/settings', label: '设置' };

export function ConnectionSettings({
  client, session, enabled, mode, ready, tun, supportsTun, reconnect, onTunReconnect,
}: {
  client: AppClient; session: SessionId | null; enabled: boolean; mode: Mode | undefined;
  ready: boolean; tun: AppSnapshot['state']['takeover']['tun']; supportsTun: boolean;
  reconnect: ApplyReceipt | undefined;
  onTunReconnect: (receipt: ApplyReceipt | undefined) => void;
}) {
  return (
    <>
      <PageTitle back={back}>连接控制</PageTitle>
      <IosGroupedSection title="系统接管">
        {mode && <ModeTile client={client} mode={mode} enabled={enabled && ready} />}
        {session && <TunTile client={client} session={session} enabled={enabled} supported={supportsTun} status={tun}
          reconnect={reconnect} onReconnect={onTunReconnect}
        />}
        {!session && <p className="ios-tile text-muted">暂无法读取连接设置</p>}
      </IosGroupedSection>
    </>
  );
}

export function RulesSettings({
  client, session, enabled, supported,
}: { client: AppClient; session: SessionId | null; enabled: boolean; supported: boolean }) {
  const { settings, read, reload } = useSettingsView(client, session, enabled);
  const rules = settings?.applicationRules;
  const routes = { profile: '配置规则', direct: '直连', reject: '拒绝', group: '指定策略组' };

  return (
    <>
      <PageTitle back={back}>应用与分流</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="应用规则">
          {rules ? (
            <>
              <IosGroupTile icon={Workflow} label="默认分流" trailing={routes[rules.defaultRoute.kind]} />
              <IosGroupTile label="已配置规则" trailing={<span className="tabular-nums">{rules.rules.length}</span>} />
            </>
          ) : (
            <IosGroupTile label={read.kind === 'loading' ? '正在读取规则' : '暂无法读取规则'} />
          )}
        </IosGroupedSection>
        <IosGroupedSection title="网络覆写">
          <IosGroupTile label="允许局域网" trailing={settingLabel(settings?.network.overrides?.allowLan)} />
          <IosGroupTile label="IPv6" trailing={settingLabel(settings?.network.overrides?.ipv6)} />
        </IosGroupedSection>
        {!supported && <p className="ios-detail px-3">此设备暂不支持应用级分流。</p>}
        {read.kind === 'error' && <Button variant="outline" onClick={reload} disabled={!enabled}>重新读取</Button>}
      </div>
    </>
  );
}

function settingLabel(value?: boolean | null) {
  return typeof value === 'boolean' ? value ? '开启' : '关闭' : '—';
}

export function AppearanceSettings({
  client, session, enabled, onThemeSaved,
}: { client: AppClient; session: SessionId | null; enabled: boolean; onThemeSaved: () => void }) {
  const view = useSettingsView(client, session, enabled);
  const [reconnect, setReconnect] = useState<ApplyReceipt>();

  return (
    <>
      <PageTitle back={back}>外观</PageTitle>
      <IosGroupedSection title="主题">
        {appearanceOptions.map(({ value, label }) => (
          <button
            key={value}
            type="button"
            className="ios-tile ios-interactive"
            aria-pressed={!!view.settings && (view.settings.appearance.theme ?? 'system') === value}
            disabled={!enabled || !view.settings || view.pending}
            onClick={async () => {
              if (!view.settings || (view.settings.appearance.theme ?? 'system') === value) return;
              const receipt = await view.save({ appearance: { ...view.settings.appearance, theme: value } });
              if (receipt?.effect === 'reconnectRequired') setReconnect(receipt);
              if (receipt) onThemeSaved();
            }}
          ><span className="ios-tile-label">{label}</span>
            {view.settings && (view.settings.appearance.theme ?? 'system') === value && <span className="text-accent" aria-hidden="true">✓</span>}
          </button>
        ))}
        <IosGroupTile label="宿主语言" trailing={view.settings?.appearance.locale ?? '—'} />
      </IosGroupedSection>
      {(view.error || view.read.kind === 'error') && <Card className="mt-4 space-y-2 p-4">
        <p role="alert" className="text-error">{view.error ?? '无法读取外观设置'}</p>
        <Button variant="outline" onClick={view.reload}>重新读取</Button>
      </Card>}
      {reconnect && (
        <ReconnectSheet
          settings={view} receipt={reconnect} onClose={() => setReconnect(undefined)}
          onConfirmed={() => { setReconnect(undefined); onThemeSaved(); }}
        />
      )}
    </>
  );
}
