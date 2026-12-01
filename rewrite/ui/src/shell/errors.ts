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
