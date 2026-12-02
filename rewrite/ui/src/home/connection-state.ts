import type { AppSnapshot, Mode, TakeoverState, TakeoverStatus } from '../api/generated';
import { connectionConfigIssue, connectionPermission, errorMessage, permissionLabels } from '../shell/errors';

export const modeLabels: Record<Mode, string> = {
  rule: '规则模式',
  global: '全局模式',
  direct: '直连模式',
};

export const takeoverLabels: Record<keyof TakeoverState, string> = {
  localListener: '本地监听',
  systemProxy: '系统代理',
  tun: 'TUN',
  vpn: 'VPN',
  vpnHttpProxy: 'VPN HTTP 代理',
};

export const takeoverStatusLabels: Record<TakeoverStatus, string> = {
  off: '未启用',
  applying: '正在启用',
  on: '已生效',
  failed: '失败',
  unsupported: '设备不支持',
};

export function takeoverItems({ capabilities, state: { takeover } }: AppSnapshot) {
  return [
    { name: 'localListener', status: takeover.localListener },
    { name: 'systemProxy', status: capabilities.systemProxy || takeover.systemProxy === 'on' || takeover.systemProxy === 'failed' ? takeover.systemProxy : 'unsupported' },
    { name: 'tun', status: capabilities.tun || takeover.tun === 'on' || takeover.tun === 'failed' ? takeover.tun : 'unsupported' },
    { name: 'vpn', status: takeover.vpn },
    { name: 'vpnHttpProxy', status: takeover.vpnHttpProxy },
  ] satisfies { name: keyof TakeoverState; status: TakeoverStatus }[];
}

export function connectionState(snapshot: AppSnapshot) {
  const { core, phase, takeover } = snapshot.state;
  const items = takeoverItems(snapshot);
  const connected = items.some(({ name, status }) => name !== 'localListener' && status === 'on');
  const local = takeover.localListener === 'on';
  const active = connected || local || core.status === 'ready'
    || phase.kind === 'running' || phase.kind === 'starting' || phase.kind === 'awaitingPermission';
  const failures = items.filter(({ status }) => status === 'failed');
  const localOnly = phase.kind === 'running' && local && !connected && failures.length === 0;
  const failureText = failures.map(({ name }) => `${takeoverLabels[name]}接管失败`).join('、');
  const permission = phase.kind === 'awaitingPermission' ? phase.capability
    : phase.kind === 'failed' && phase.error.code === 'permission_denied'
      ? connectionPermission(phase.error.field)
      : null;

  function present(title: string, detail: string, tone: 'neutral' | 'success' | 'warning' | 'error') {
    return { title, detail, tone, connected, localOnly, active, permission };
  }

  switch (phase.kind) {
    case 'starting': return present('启动中', '正在准备连接', 'neutral');
    case 'awaitingPermission': return present('等待授权', `请允许${permissionLabels[phase.capability]}`, 'warning');
    case 'stopping': return present('停止中', '正在等待宿主确认', 'neutral');
    case 'suspended': return present('连接已挂起', connected ? '接管仍报告为生效' : '宿主已暂停连接', 'warning');
    case 'failed': return present(
      phase.error.code === 'permission_denied' ? '权限被拒绝' : '运行失败',
      phase.error.code === 'permission_denied' && permission
        ? `请检查${permissionLabels[permission]}授权`
        : failureText || (phase.error.code === 'permission_denied' ? '请检查系统授权'
          : connectionConfigIssue(phase.error)?.detail ?? errorMessage(phase.error)),
      'error',
    );
    case 'running':
    case 'stopped':
      if (failures.length) return present(active ? '部分接管失败' : '接管失败', failureText, 'error');
      if (connected) return present('已连接', modeLabels[core.mode], 'success');
      if (localOnly) return present('本地代理已开启', '系统流量未接管', 'warning');
      if (active) return present('接管未生效', '系统流量未接管', 'warning');
      return present('已断开', modeLabels[core.mode], 'neutral');
  }
}
