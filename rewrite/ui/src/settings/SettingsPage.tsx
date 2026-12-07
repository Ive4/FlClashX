import { Activity, ArchiveRestore, CircleHelp, Cloud, FileClock, Filter, Layers3, Moon, Network, Route, Settings2 } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type {
  AppSnapshot, ApplyReceipt, Capabilities, Mode, ProfileRevision, SessionId, SettingsPatch, SubscriptionUserAgent, Theme,
} from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink, IosGroupTile } from '../components/ui/ios-grouped';
import { Switch } from '../components/ui/switch';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import { applicationRuleCountLabel, ModeTile, ReconnectSheet, TunTile, useSettingsView } from './SettingsControls';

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

export const SettingsPage = memo(function SettingsPage({ client, session, enabled, capabilities }: {
  client: AppClient; session: SessionId | null; enabled: boolean; capabilities: Capabilities | undefined;
}) {
  const { settings } = useSettingsView(client, session, enabled && !!capabilities?.desktopAppRoutes);
  return (
    <>
      <PageTitle>设置</PageTitle>
      <div className="ios-stack settings-index">
        <IosGroupedSection title="连接与代理">
          <IosGroupLink to="/settings/connection" icon={Network} label="连接控制" detail="出站模式、TUN、订阅下载" />
          <IosGroupLink to="/settings/network" icon={Settings2} label="网络覆写" detail="混合端口、IPv6、DNS" />
          <IosGroupLink to="/settings/appearance" icon={Moon} label="外观" />
        </IosGroupedSection>
        <IosGroupedSection title="分流与规则">
          <IosGroupLink to="/settings/applications" icon={Route} label="应用代理"
            detail={applicationRuleCountLabel(settings?.applicationRules.rules.length)} />
          <IosGroupLink to="/settings/resources" icon={Layers3} label="资源" detail="规则集、订阅脚本" />
        </IosGroupedSection>
        <IosGroupedSection title="数据恢复">
          <IosGroupLink to="/settings/local-backup" icon={ArchiveRestore} label="本地备份" detail="导出和恢复" />
          <IosGroupLink to="/settings/webdav" icon={Cloud} label="WebDAV" detail="云端备份" />
          <IosGroupLink to="/settings/github" icon={Cloud} label="GitHub" detail="云端备份" />
          <IosGroupLink to="/settings/gitee" icon={Cloud} label="Gitee" detail="云端备份" />
          <IosGroupLink to="/settings/legacy-restore" icon={ArchiveRestore} label="恢复旧版订阅" />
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
const subscriptionUserAgentPresets: readonly string[] = ['clash-verge/v2.4.2', 'ClashforWindows/0.19.23'];
type SettingsView = ReturnType<typeof useSettingsView>;
type ConnectionSetting = 'startup' | 'shortcut' | 'userAgent';

function SubscriptionDownloadSettings({
  view, enabled,
}: { view: SettingsView; enabled: boolean }) {
  const saved = view.settings?.network.subscriptionUserAgent;
  const checkCertificate = view.settings?.network.subscriptionCheckCertificate;
  const presets = [...subscriptionUserAgentPresets, ...(view.settings?.network.subscriptionUserAgentPresets ?? [])];
  const [draft, setDraft] = useState<string>();
  const current = saved?.kind === 'custom' ? saved.value : 'FlClashX';
  const value = draft ?? current;
  const valid = value.trim().length > 0 && /^[ -~]{1,512}$/.test(value);
  const disabled = !enabled || view.pending;

  async function save(agent: SubscriptionUserAgent) {
    if (await view.save({ network: { subscriptionUserAgent: agent } })) setDraft(undefined);
  }

  return (
    <IosGroupedSection title="订阅下载" className="mt-4">
      {saved ? (
        <div className="space-y-3 p-4">
          <label className="block space-y-2">
            <span className="font-medium">订阅 User-Agent</span>
            <input
              className="ios-field w-full"
              value={value} maxLength={512} disabled={disabled}
              autoCapitalize="none" spellCheck={false} aria-invalid={!valid}
              onChange={(event) => setDraft(event.target.value)}
            />
          </label>
          {!valid && <p role="alert" className="ios-detail text-error">请输入 1 到 512 个可打印的 ASCII 字符。</p>}
          <p className="ios-detail">保存后用于订阅下载，并在下次应用配置或启动连接时用于未单独设置 User-Agent 的 Core Provider。</p>
          <label className="block space-y-2">
            <span className="font-medium">User-Agent 预设</span>
            <select
              className="ios-field w-full"
              value={presets.includes(value) ? value : ''}
              disabled={disabled}
              onChange={(event) => setDraft(event.target.value)}
            >
              <option value="" disabled>选择预设</option>
              {presets.map((preset) => <option key={preset} value={preset}>{preset}</option>)}
            </select>
          </label>
          <div className="flex gap-2">
            <Button disabled={disabled || !valid || value === current}
              onClick={() => void save({ kind: 'custom', value })}>保存</Button>
            <Button variant="outline" disabled={disabled || (saved.kind === 'default' && value === current)}
              onClick={() => saved.kind === 'default' ? setDraft(undefined) : void save({ kind: 'default' })}>恢复默认</Button>
          </div>
          {typeof checkCertificate === 'boolean' && (
            <div className="flex items-center justify-between gap-3">
              <div className="space-y-1">
                <label className="font-medium" htmlFor="subscription-check-certificate">校验订阅服务器 TLS 证书</label>
                <p className="ios-detail" id="subscription-check-certificate-detail">
                  关闭后，订阅下载会接受不可信证书，可能遭到中间人攻击。
                </p>
              </div>
              <Switch id="subscription-check-certificate" aria-describedby="subscription-check-certificate-detail"
                checked={checkCertificate} disabled={disabled}
                onCheckedChange={(value) => void view.save({ network: { subscriptionCheckCertificate: value } })} />
            </div>
          )}
          {view.error && <p role="alert" className="text-error">{view.error}</p>}
        </div>
      ) : (
        <IosGroupTile label={view.read.kind === 'loading' ? '正在读取订阅下载设置' : '订阅下载设置不可用'}
          trailing={view.read.kind === 'error' && <Button variant="outline" disabled={!enabled} onClick={view.reload}>重新读取</Button>}
        />
      )}
    </IosGroupedSection>
  );
}

function ConnectionShortcutSettings({
  view, enabled,
}: { view: SettingsView; enabled: boolean }) {
  const [draft, setDraft] = useState<string>();
  const status = view.settings?.connectionShortcutStatus;
  const readError = view.read.kind === 'error' ? view.read.error : null;
  const diagnostic = isAppError(readError) && readError.field === 'diagnosticMode';
  const hostWindow: Window & { __FLCLASH_VIEWER__?: string } = window;
  if (!status && !hostWindow.__FLCLASH_VIEWER__) return null;

  const error = view.error ?? (
    status?.kind === 'unavailable' ? errorMessage(status.error)
      : diagnostic ? '诊断模式下无法使用全局快捷键。'
        : readError ? '暂无法读取快捷键设置。' : null
  );
  const saved = view.settings?.desktop.toggleConnectionShortcut ?? '';
  const value = draft ?? saved;
  const accelerator = value.trim();
  const disabled = !enabled || !status || view.pending;

  async function save(shortcut: string) {
    if (await view.save({ desktop: { toggleConnectionShortcut: shortcut } })) setDraft(undefined);
  }

  return (
    <IosGroupedSection title="快捷键" className="mt-4">
      <div className="space-y-3 p-4">
        <label className="block space-y-2">
          <span className="font-medium">启动或停止连接</span>
          <input
            className="ios-field w-full" value={value} maxLength={128}
            placeholder="Ctrl+Shift+M" aria-describedby="connection-shortcut-detail"
            autoCapitalize="none" spellCheck={false} disabled={disabled}
            onChange={(event) => setDraft(event.target.value)}
          />
        </label>
        <p id="connection-shortcut-detail" className="ios-detail">
          {status?.kind === 'disabled' ? '未启用。' : ''}
          组合键在应用于后台运行时也有效。
        </p>
        <div className="flex gap-2">
          <Button disabled={disabled || !accelerator || (accelerator === saved && status?.kind !== 'unavailable')}
            onClick={() => void save(accelerator)}>保存</Button>
          <Button variant="outline" disabled={disabled || !saved}
            onClick={() => void save('')}>停用</Button>
        </div>
        {error && <p role="alert" className="text-error">{error}</p>}
        {!diagnostic && view.read.kind === 'error' && (
          <Button variant="outline" disabled={!enabled} onClick={view.reload}>重新读取</Button>
        )}
      </div>
    </IosGroupedSection>
  );
}

function DesktopConnectionSettings({ view, enabled }: { view: SettingsView; enabled: boolean }) {
  const loginLaunch = view.settings?.loginLaunchStatus;
  const autoConnect = view.settings?.desktop.autoConnect;
  const runInBackground = view.settings?.desktop.runInBackground;
  const silentStart = view.settings?.desktop.silentStart;
  const disabled = !enabled || view.pending;
  if (loginLaunch == null && autoConnect == null && runInBackground == null && silentStart == null) return null;

  return (
    <IosGroupedSection title="启动与关闭" className="mt-4">
      {loginLaunch && <IosGroupTile
        label="开机自启动"
        detail={loginLaunch.kind === 'requiresApproval' ? '请在系统设置的登录项中允许 FlClashX。'
          : loginLaunch.kind === 'unavailable' ? errorMessage(loginLaunch.error)
          : '登录系统后打开应用。系统设置可管理启动项。'}
        trailing={<Switch
          aria-label="开机自启动"
          checked={loginLaunch.kind === 'registered' || loginLaunch.kind === 'requiresApproval'}
          disabled={disabled || loginLaunch.kind === 'unavailable'}
          onCheckedChange={(enabled) => void view.setLaunchAtLogin(enabled)}
        />}
      />}
      {typeof autoConnect === 'boolean' && <IosGroupTile
        label="启动时自动连接" detail="下次打开应用时启动本地代理。"
        trailing={<Switch aria-label="启动时自动连接" checked={autoConnect} disabled={disabled}
          onCheckedChange={(autoConnect) => void view.save({ desktop: { autoConnect } })} />}
      />}
      {typeof silentStart === 'boolean' && <IosGroupTile
        label="静默启动" detail="下次启动时隐藏主窗口，可从托盘或程序坞打开。"
        trailing={<Switch aria-label="静默启动" checked={silentStart} disabled={disabled}
          onCheckedChange={(silentStart) => void view.save({ desktop: { silentStart } })} />}
      />}
      {typeof runInBackground === 'boolean' && <IosGroupTile
        label="关闭窗口时保持运行" detail="开启后，关闭窗口会保留连接。退出应用会停止连接。"
        trailing={<Switch aria-label="关闭窗口时保持运行" checked={runInBackground} disabled={disabled}
          onCheckedChange={(runInBackground) => void view.save({ desktop: { runInBackground } })} />}
      />}
      {view.error && <p className="ios-tile text-error" role="alert">{view.error}</p>}
    </IosGroupedSection>
  );
}

export function ConnectionSettings({
  client, session, enabled, mode, ready, tun, supportsTun, tunUnavailable, reconnect, onTunReconnect,
}: {
  client: AppClient; session: SessionId | null; enabled: boolean; mode: Mode | undefined;
  ready: boolean; tun: AppSnapshot['state']['takeover']['tun']; supportsTun: boolean;
  tunUnavailable: AppSnapshot['capabilities']['tunUnavailable'];
  reconnect: ApplyReceipt | undefined;
  onTunReconnect: (receipt: ApplyReceipt | undefined) => void;
}) {
  const view = useSettingsView(client, session, enabled);
  const saving = useRef(false);
  const [lastSetting, setLastSetting] = useState<ConnectionSetting>();
  const [savedRevision, setSavedRevision] = useState<ProfileRevision>();
  const pending = view.pending || (view.settings !== null && savedRevision !== undefined
    && BigInt(view.settings.revision) < BigInt(savedRevision));

  function settingView(setting: ConnectionSetting): SettingsView {
    return {
      ...view,
      pending,
      error: setting === lastSetting ? view.error : undefined,
      async save(patch: SettingsPatch) {
        if (!enabled || pending || saving.current) return null;
        saving.current = true;
        setLastSetting(setting);
        try {
          const receipt = await view.save(patch);
          if (receipt) setSavedRevision(receipt.savedRevision);
          return receipt;
        } finally {
          saving.current = false;
        }
      },
    };
  }

  return (
    <>
      <PageTitle back={back}>连接控制</PageTitle>
      <IosGroupedSection title="系统接管">
        {mode && <ModeTile client={client} mode={mode} enabled={enabled && ready} />}
        {session && <TunTile client={client} session={session} enabled={enabled} supported={supportsTun}
          unavailable={tunUnavailable} status={tun}
          reconnect={reconnect} onReconnect={onTunReconnect}
        />}
        {!session && <p className="ios-tile text-muted">暂无法读取连接设置</p>}
      </IosGroupedSection>
      <DesktopConnectionSettings view={settingView('startup')} enabled={enabled} />
      <ConnectionShortcutSettings view={settingView('shortcut')} enabled={enabled} />
      <SubscriptionDownloadSettings key={session} view={settingView('userAgent')} enabled={enabled} />
    </>
  );
}

export function AppearanceSettings({
  client, session, enabled, onThemeSaved,
}: { client: AppClient; session: SessionId | null; enabled: boolean; onThemeSaved: () => void }) {
  const view = useSettingsView(client, session, enabled);
  const [reconnect, setReconnect] = useState<ApplyReceipt>();
  const savedTheme = view.settings?.appearance.theme;
  const currentTheme = savedTheme ?? 'system';

  return (
    <>
      <PageTitle back={back}>外观</PageTitle>
      <IosGroupedSection title="主题">
        {appearanceOptions.map(({ value, label }) => (
          <button
            key={value}
            type="button"
            className="ios-tile ios-interactive"
            aria-pressed={!!view.settings && currentTheme === value}
            disabled={!enabled || !view.settings || view.pending}
            onClick={async () => {
              if (!view.settings || savedTheme === value) return;
              const receipt = await view.save({ appearance: { theme: value } });
              if (receipt?.effect === 'reconnectRequired') setReconnect(receipt);
              if (receipt) onThemeSaved();
            }}
          ><span className="ios-tile-label">{label}</span>
            {view.settings && currentTheme === value && <span className="text-accent" aria-hidden="true">✓</span>}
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
