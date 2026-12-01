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
  if (error.code === 'validation_failed' && error.field === 'draftConfirmation') {
    return '请打开订阅编辑页，确认并重新保存草稿后再应用';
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
