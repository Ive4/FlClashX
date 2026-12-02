import type { ErrorCode, PermissionCapability } from '../api/generated';
import { isAppError } from '../api/generated.validators';

const errorLabels: Record<ErrorCode, string> = {
  unsupported_config: '宿主暂不支持此功能',
  permission_denied: '权限被拒绝',
  validation_failed: '配置验证失败',
  version_conflict: '版本已变化，请重新读取',
  stale_session: '宿主会话已变化，请重新读取',
  network_unavailable: '网络或宿主暂不可用',
  signature_invalid: '签名验证失败',
  port_in_use: '本地代理端口已被占用',
};

export const permissionLabels: Record<PermissionCapability, string> = {
  systemProxy: '系统代理',
  tun: 'TUN',
  vpn: 'VPN',
  qrCameraImport: '相机',
  backgroundControls: '后台操作',
};

export function errorMessage(error: unknown) {
  if (!isAppError(error)) return '操作失败，请重试';
  if (error.code === 'port_in_use' && error.port_conflict) {
    return `本地代理端口 ${error.port_conflict.port} 已被占用`;
  }
  if (error.code === 'validation_failed' && error.field === 'draftConfirmation') {
    return '请打开订阅编辑页，确认并重新保存草稿后再应用';
  }
  if (error.field === 'systemProxyAuthentication') {
    return '此配置的本地代理要求认证。请关闭系统代理选项，再使用本地代理连接。';
  }
  if (error.field === 'systemProxyListenerChanged') {
    return '新配置会改变系统代理使用的端口或认证。请断开连接后应用。';
  }
  if (error.code === 'validation_failed') {
    if (error.field === 'overrides.mixedPort') return '请输入 1 至 65535 之间的端口号。';
    if (error.field === 'overrides.dns.servers') return '请检查上游 DNS，每行只能填写一个地址。';
    if (error.field === 'overrides.dns.hosts') return '请检查 Hosts 的 IP 地址，域名只能填写一次。';
  }
  if (error.field === 'toggleConnectionShortcut') {
    switch (error.code) {
      case 'validation_failed': return '请输入有效的组合键，例如 Ctrl+Shift+M。';
      case 'permission_denied': return '此组合键已被 Windows 或其他应用占用。';
      case 'network_unavailable': return 'Windows 暂时无法注册此快捷键，请重试。';
      case 'unsupported_config': return '诊断模式下无法使用全局快捷键。';
    }
  }
  return errorLabels[error.code];
}

export function profileSourceError(error: unknown) {
  if (isAppError(error) && error.field === 'expire' && error.code === 'validation_failed') {
    return '订阅已到期，续费后可重新更新。';
  }
  if (isAppError(error) && error.field === 'ageCredential') {
    if (error.code === 'validation_failed') {
      return '无法读取 age 身份文件，请选择有效的文本密钥文件后重试';
    }
    if (error.code === 'permission_denied') {
      return '请重试，并在文件选择器中选择与此订阅匹配的 age 身份文件';
    }
  }
  return errorMessage(error);
}

export function connectionConfigIssue(error: unknown) {
  if (!isAppError(error) || (error.code !== 'validation_failed' && error.code !== 'unsupported_config')) return;
  const field = error.field ?? '';
  if (field === 'enabledIds') {
    return { detail: '请选择并应用一份订阅，再连接。', to: '/profiles', label: '选择订阅' };
  }
  if (field === 'sources') {
    return { detail: '所选订阅没有可用配置。请更新订阅并重新应用。', to: '/profiles', label: '检查订阅' };
  }
  if (field.startsWith('overrides.') && field !== 'overrides.authentication') {
    const label = '检查网络覆写';
    const detail = ['overrides.mixedPort', 'overrides.dns.servers', 'overrides.dns.hosts'].includes(field)
      ? errorMessage(error) : '请检查网络覆写设置，再应用配置。';
    return { detail, to: '/settings/network', label };
  }
  if (field === 'applicationRules' || field.startsWith('applicationRules.')) {
    return { detail: '请检查应用分流规则及其引用的代理组。', to: '/settings/rules', label: '检查应用分流' };
  }
  if (error.profile_id !== null) {
    if (field === 'proxy-groups') {
      return { detail: '所选订阅的代理组无法加载。请检查代理组引用的节点或代理组。', to: '/profiles', label: '检查订阅' };
    }
    const detail = field === 'rules'
      ? '所选订阅的分流规则无法应用。请检查规则引用的代理或代理组。'
      : error.code === 'unsupported_config'
        ? '所选订阅包含此版本不支持的配置。请更新订阅或更换配置。'
        : '所选订阅的配置无法加载。请更新订阅或检查配置内容。';
    return { detail, to: '/profiles', label: '检查订阅' };
  }
}

export function profileScriptError(error: unknown) {
  if (isAppError(error)) {
    switch (error.field) {
      case 'scriptFile': return '无法读取脚本，请重新选择不超过 1 MiB 的 UTF-8 JavaScript 文件';
      case 'scriptSource': return '仅支持无资源引用的 URL 订阅或自定义 YAML';
      case 'scriptProtected': return '受保护的订阅不能运行脚本';
      case 'scriptInput': return '请提供有效的 YAML 配置';
      case 'script': return 'JavaScript 执行失败，请检查脚本及 main 函数';
      case 'scriptTimeout': return 'JavaScript 执行超时';
      case 'scriptOutput': return '脚本结果未通过配置验证';
      case 'scriptBusy': return '另一脚本正在运行，请稍后重试';
      case 'scriptRevision': return '已保存的脚本已变更，请重新打开编辑页';
    }
  }
  return errorMessage(error);
}

export function connectionPermission(field: string | null) {
  switch (field) {
    case 'systemProxy':
    case 'tun':
    case 'vpn':
      return field;
    default:
      return null;
  }
}
