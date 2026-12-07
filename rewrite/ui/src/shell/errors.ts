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
  if (error.code === 'network_unavailable') {
    switch (error.field) {
      case 'coreExit': return '代理核心已意外退出。点击「连接」可重试。';
      case 'startDeadline': return '连接启动超时。请稍候重试，或打开连接诊断查看详情。';
      case 'processExitUnconfirmed': return '旧代理核心尚未确认退出。请稍候重试，或打开连接诊断查看详情。';
      case 'dnsBootstrap': return '引导 DNS 无法解析上游服务器，请检查引导 DNS 设置。';
    }
  }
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
  if (error.field === 'backupDestination') return '无法写入备份文件，请选择可写入的 ZIP 保存位置。';
  if (error.field === 'backupSize') return '备份超过可恢复的 ZIP 大小或文件数上限。';
  switch (error.field) {
    case 'subscriptionClipboard': return '无法写入剪贴板，请重试。';
    case 'subscriptionQrSize': return '订阅链接太长，无法生成二维码。可以复制订阅链接分享。';
    case 'tunDefaultRoute': return 'Windows 缺少可用的 IPv4 默认路由，无法启动 TUN。请连接网络后重试，或关闭 TUN 后使用本地代理。';
    case 'tunInstallerUnavailable': return '暂未发布适用于此设备的 Windows TUN 签名安装包。';
    case 'tunInstallerArchitecture': return '无法识别 Windows 的处理器架构，请重试。';
    case 'tunInstallerBusy': return '已有一个 TUN 安装向导正在运行，请完成或关闭后重试。';
    case 'tunInstallerDownload': return '无法从 GitHub 下载 TUN 安装包，请检查网络后重试。';
    case 'tunInstallerDisk': return '无法保存 TUN 安装包，请检查临时目录的权限和磁盘空间。';
    case 'tunInstallerLaunch': return '无法启动 TUN 安装向导，请重试。';
    case 'tunInstaller': return error.code === 'signature_invalid' ? 'TUN 安装包未通过签名或完整性验证。'
      : 'Windows 管理员授权已取消或被拒绝，可以重新安装。';
    case 'profileExport': return '这份订阅没有可导出的配置，请先更新或保存配置。';
    case 'profileExportDestination': return '无法保存配置，请确认文件扩展名与保存对话框显示的类型一致，并选择可写入的位置。';
    case 'webDavUrl': return '请输入有效的 WebDAV 地址，并在单独的字段填写账号和密码。';
    case 'webDavFileName': return '请填写文件名，文件名中不能包含路径。';
    case 'webDavUsername': return '请检查 WebDAV 用户名。';
    case 'webDavPassword': return '请重新填写与此 WebDAV 地址和用户名对应的密码。';
    case 'webDavAuthentication': return 'WebDAV 拒绝了请求，请检查账号密码和目录权限。';
    case 'webDavBackupMissing': return '未找到 WebDAV 备份，请检查地址和文件名。';
    case 'webDavBackupChanged': return '远端备份已变化，请重新检查后再上传。';
    case 'webDavAccount': return 'WebDAV 设置已变化，请重新读取。';
    case 'webDavRedirect': return '服务器重定向了请求，请填写最终的 WebDAV 地址。';
    case 'webDavNetwork': return '无法完成 WebDAV 请求，请检查服务地址和网络。';
    case 'snippetToken': return '请输入有效的个人访问令牌。';
    case 'snippetAuthentication': return '提供方拒绝了请求，请检查令牌和代码片段权限。';
    case 'snippetAccount': return '账号已变化，请重新读取或连接账号。';
    case 'snippetBackup': return '备份格式无效，或文件不属于当前账号。';
    case 'snippetBackupMissing': return '未找到远端备份，请刷新备份列表。';
    case 'snippetBackupChanged': return '远端备份已变化，请刷新列表后重试。';
    case 'snippetBackupSize': return '备份超过云端上传或下载的大小上限。';
    case 'snippetListSize': return '代码片段数量超过读取上限。';
    case 'snippetPassword': return '请检查备份密码。创建备份时需输入 12 到 1024 个字符。';
    case 'snippetDecryption': return '无法解密备份，请检查密码或备份文件。';
    case 'snippetRateLimit': return '请求过于频繁，请稍后重试。';
    case 'snippetAuthorizationConfiguration': return '此版本未配置浏览器授权。可使用个人访问令牌。';
    case 'snippetAuthorizationNetwork': return '授权服务暂不可用，请检查网络连接。';
    case 'snippetAuthorizationExpired': return '授权已过期，请重新连接账号。';
    case 'snippetAuthorizationDenied': return '授权申请已被拒绝。';
    case 'snippetAuthorizationScope': return '授权缺少代码片段或账号访问权限。';
    case 'snippetAuthorizationCancelled': return '授权已取消。';
    case 'snippetAuthorizationBrowser': return '无法打开浏览器，可以重试或使用个人访问令牌。';
    case 'legacySchema': return '所选备份的数据库结构暂不支持合并。';
    case 'legacyBackupVersion': return '所选备份的配置版本暂不支持合并。';
    case 'legacyDatabase':
    case 'legacyArchive': return '所选备份的文件或数据有损坏，无法合并。';
    case 'snippetNetwork':
    case 'snippetRedirect': return '无法访问云端备份服务，请检查网络连接。';
  }
  if (error.code === 'validation_failed') {
    if (error.field === 'overrides.mixedPort') return '请输入 1 至 65535 之间的端口号。';
    if (error.field === 'overrides.dns.servers') return '请检查上游 DNS，每行只能填写一个地址。';
    if (error.field === 'overrides.dns.bootstrapServers') return '引导 DNS 每行只能填写一个 IP 地址。';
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
  if (isAppError(error) && error.code === 'network_unavailable' && error.field === 'tunDefaultRoute') {
    return { detail: errorMessage(error), to: '/settings/connection', label: '打开连接设置' };
  }
  if (isAppError(error) && error.code === 'network_unavailable' && error.field === 'dnsBootstrap') {
    return { detail: errorMessage(error), to: '/settings/network', label: '检查引导 DNS' };
  }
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
    const detail = ['overrides.mixedPort', 'overrides.dns.servers', 'overrides.dns.bootstrapServers', 'overrides.dns.hosts'].includes(field)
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
