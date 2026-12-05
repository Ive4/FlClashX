import { Network } from 'lucide-react';
import { memo, useId, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  ApplyReceipt, AppSnapshot, Mode, ReadRequest, SessionId, SettingsAction, SettingsPatch,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { IosGroupTile } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';
import { takeoverStatusLabels } from '../home/connection-state';
import { outboundModes, OutboundModeCard } from '../home/DashboardCards';
import { errorMessage } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';

const settingsRequest = { kind: 'settings', query: { kind: 'get' } } satisfies ReadRequest;

export function applicationRuleCountLabel(count?: number): string | undefined {
  return count === undefined ? undefined : count > 0 ? `${count} 条规则` : '跟随默认规则';
}

export const ModeTile = memo(function ModeTile({
  client, mode, enabled, dashboard = false,
}: { client: AppClient; mode: Mode; enabled: boolean; dashboard?: boolean }) {
  const labelId = useId();
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const [error, setError] = useState<string>();

  async function change(value: Mode) {
    if (!enabled || inFlight.current || mode === value) return;
    inFlight.current = true;
    setPending(true);
    setError(undefined);
    try {
      await client.write({ requestId: newRequestId(), action: { kind: 'runtime', action: { kind: 'setMode', mode: value } } });
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      inFlight.current = false;
      setPending(false);
    }
  }

  if (dashboard) return (
    <OutboundModeCard mode={mode} disabled={!enabled || pending} pending={pending} error={error}
      onChange={({ value }) => void change(value)} />
  );

  return (
    <IosGroupTile
      className="flex-wrap"
      label={<span id={labelId}>出站模式</span>}
      detail={error && <span role="alert" className="text-error">{error}</span>}
      trailing={(
        <div className="ios-segments ml-auto" role="group" aria-labelledby={labelId} aria-busy={pending}>
          {outboundModes.map(({ value, label }) => (
            <Button
              key={value}
              variant="plain"
              className="ios-segment"
              aria-pressed={mode === value}
              disabled={!enabled || pending}
              onClick={() => void change(value)}
            >{label}</Button>
          ))}
        </div>
      )}
    />
  );
});

export function useSettingsView(client: AppClient, session: SessionId | null, enabled: boolean, externalRefresh = 0) {
  const [reloadIndex, setReloadIndex] = useState(0);
  const [pending, setPending] = useState(false);
  const inFlight = useRef(false);
  const [error, setError] = useState<string>();
  const read = useAppRead(client, settingsRequest, session, { enabled, refresh: reloadIndex + externalRefresh });
  const settings = read.kind === 'success' && read.reply.kind === 'settings' ? read.reply.settings : null;

  function reload() {
    setReloadIndex((value) => value + 1);
  }

  async function submit(action: SettingsAction): Promise<ApplyReceipt | null> {
    if (!enabled || inFlight.current) return null;
    inFlight.current = true;
    setPending(true);
    setError(undefined);
    try {
      const answer = await client.write({ requestId: newRequestId(), action: { kind: 'settings', action } });
      if (answer.kind !== 'settings') return null;
      if (answer.reply.kind === 'setLaunchAtLogin') return null;
      if (answer.reply.receipt.issues.length) {
        setError(errorMessage(answer.reply.receipt.issues[0]));
        return null;
      }
      return answer.reply.receipt;
    } catch (reason) {
      setError(errorMessage(reason));
      return null;
    } finally {
      reload();
      inFlight.current = false;
      setPending(false);
    }
  }

  return {
    settings, read, reload, pending, error, clearError: () => setError(undefined),
    save: (patch: SettingsPatch) => settings
      ? submit({ kind: 'save', expected: settings.revision, patch })
      : Promise.resolve(null),
    setLaunchAtLogin: (enabled: boolean) => submit({ kind: 'setLaunchAtLogin', enabled }),
    confirmReconnect: (receipt: ApplyReceipt) => submit({
      kind: 'confirmReconnect', revision: receipt.savedRevision,
    }),
  };
}

export function ReconnectSheet({
  settings, receipt, onClose, onConfirmed,
}: {
  settings: ReturnType<typeof useSettingsView>;
  receipt: ApplyReceipt;
  onClose: () => void;
  onConfirmed: () => void;
}) {
  return (
    <IosSheet title="重新连接" onClose={onClose}>
      <p className="mb-3 text-muted">设置已保存。重新连接会短暂中断现有连接。</p>
      {settings.error && <p role="alert" className="mb-2 text-error">{settings.error}</p>}
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="plain" onClick={onClose}>稍后</Button>
        <Button disabled={settings.pending} onClick={async () => {
          const confirmed = await settings.confirmReconnect(receipt);
          if (confirmed && confirmed.effect !== 'reconnectRequired') onConfirmed();
        }}>重新连接</Button>
      </div>
    </IosSheet>
  );
}

export const TunTile = memo(function TunTile({
  client, session, enabled, supported, unavailable, status, reconnect, onReconnect,
}: {
  client: AppClient;
  session: SessionId;
  enabled: boolean;
  supported: boolean;
  unavailable?: AppSnapshot['capabilities']['tunUnavailable'];
  status: AppSnapshot['state']['takeover']['tun'];
  reconnect: ApplyReceipt | undefined;
  onReconnect: (receipt: ApplyReceipt | undefined) => void;
}) {
  const labelId = useId();
  const view = useSettingsView(client, session, enabled && supported);
  const observedOn = status === 'on';
  const configuredOn = view.settings?.network.tun ?? observedOn;
  const [showReconnect, setShowReconnect] = useState(false);
  const detail = unavailable === 'signedPackageRequired' ? '请安装支持 TUN 的 Windows 签名安装包。'
    : unavailable === 'systemIntegrationUnavailable' ? 'Windows 系统接管初始化失败，请重启应用后重试。'
      : !supported ? '当前宿主未提供 TUN'
        : reconnect ? '已保存，重新连接后生效'
          : view.read.kind === 'error' ? '暂无法读取 TUN 设置'
            : configuredOn && status === 'off' ? '下次连接时接管系统流量'
              : `接管系统流量 · ${takeoverStatusLabels[status]}`;

  async function change(tun: boolean) {
    if (!view.settings) return;
    const saved = await view.save({ network: { tun } });
    if (saved) {
      const needsReconnect = saved.effect === 'reconnectRequired';
      onReconnect(needsReconnect ? saved : undefined);
      setShowReconnect(needsReconnect);
    }
  }

  return (
    <>
      <IosGroupTile
        icon={Network}
        label={<span id={labelId}>虚拟网卡（TUN）</span>}
        detail={<>
          {detail}
          {view.error && <span className="block text-error" role="alert">{view.error}</span>}
          {supported && view.read.kind === 'error' && (
            <Button variant="plain" className="-ml-2" disabled={!enabled} onClick={view.reload}>重新读取</Button>
          )}
          {reconnect && !showReconnect && (
            <Button variant="plain" className="-ml-2" onClick={() => setShowReconnect(true)}>重新连接</Button>
          )}
        </>}
        trailing={(
          <Switch
            aria-labelledby={labelId}
            checked={configuredOn}
            disabled={!enabled || !supported || !view.settings || view.pending || status === 'applying'}
            onCheckedChange={(value) => void change(value)}
          />
        )}
      />
      {reconnect && showReconnect && (
        <ReconnectSheet
          settings={view}
          receipt={reconnect}
          onClose={() => setShowReconnect(false)}
          onConfirmed={() => {
            onReconnect(undefined);
            setShowReconnect(false);
          }}
        />
      )}
    </>
  );
});
