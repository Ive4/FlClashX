import { isDesktop, type UiPlatform } from './sample-data';
import { choice, field, toggle, type FieldGroup } from './view';

type FormDescription = { title: string; groups: FieldGroup[]; note?: string };

const dns: FormDescription = {
  title: 'DNS 覆写',
  groups: [
    { title: '选项', fields: [
      toggle('enable', '启用 DNS', true), field('listen', '监听地址', '127.0.0.1:1053'),
      field('routingMark', '监听路由标记', '0', 'number'), toggle('useHosts', '使用 Hosts', true),
      toggle('useSystemHosts', '使用系统 Hosts', true), toggle('ipv6', 'IPv6'),
      field('ipv6Timeout', 'IPv6 超时（毫秒）', '100', 'number'), toggle('respectRules', '遵循路由规则'),
      toggle('preferH3', '优先 HTTP/3'), choice('cacheAlgorithm', '缓存算法', ['LRU', 'ARC']),
      field('cacheMaxSize', '缓存容量', '4096', 'number'), choice('mode', '增强模式', ['Fake-IP', 'Redir-Host', 'Normal']),
    ] },
    { title: 'Fake-IP', fields: [
      field('fakeIpRange', 'IP 地址池', '198.18.0.1/16'), field('fakeIpRange6', 'IPv6 地址池', 'fc00::/18'),
      field('fakeIpFilter', '过滤域名', '*.lan\n*.local', 'multiline'),
      choice('filterMode', '过滤模式', ['黑名单', '白名单', '按规则']), field('fakeIpTtl', '缓存 TTL（秒）', '1', 'number'),
    ] },
    { title: '域名服务器', fields: [
      field('default', '默认域名服务器', '192.0.2.53', 'multiline'),
      field('nameserver', '域名服务器', 'https://dns.example/dns-query', 'multiline'),
      field('policy', '域名服务器策略', 'domain:example,https://dns.example/dns-query', 'multiline'),
      field('fallback', '备用域名服务器', '', 'multiline'), toggle('fallbackLazy', '按需请求备用服务器'),
      field('proxy', '代理节点解析服务器', '', 'multiline'),
      field('proxyPolicy', '代理节点解析策略', '', 'multiline'),
      field('direct', '直连解析服务器', '', 'multiline'),
      toggle('directPolicy', '直连解析遵循策略'),
    ] },
    { title: '备用过滤', fields: [
      toggle('geoip', 'GeoIP'), field('geoipCode', 'GeoIP 地区', 'CN'),
      field('geosite', 'GeoSite', '', 'multiline'), field('ipcidr', 'IP-CIDR', '', 'multiline'),
      field('domains', '域名', '', 'multiline'),
    ] },
  ],
};

const tun: FormDescription = {
  title: '虚拟网卡',
  groups: [
    { title: '接管', fields: [
      toggle('enable', '启用虚拟网卡'), choice('stack', '网络栈', ['系统', 'gVisor', '混合']),
      field('device', '网卡名称', 'FlClash'), field('mtu', 'MTU', '1500', 'number'),
      toggle('strict', '严格路由'), toggle('auto', '自动路由', true),
      toggle('interface', '自动选择出站网卡', true), field('outbound', '出站网卡名称'),
      field('dnsHijack', 'DNS 劫持', 'any:53', 'multiline'),
    ] },
    { title: '连接与路由', fields: [
      field('routes', '路由地址', '', 'multiline'), field('excludes', '排除路由', '192.168.0.0/16', 'multiline'),
      field('udpTimeout', 'UDP 超时（秒）', '300', 'number'), toggle('disableIcmp', '禁用 ICMP 转发'),
      toggle('gso', 'GSO'), field('keepAlive', 'TCP Keep-Alive（秒）', '30', 'number'),
      field('uid', 'UID 过滤', '', 'multiline'), field('port', '端口过滤', '', 'multiline'),
      field('interfaces', '网卡过滤', '', 'multiline'),
    ] },
  ],
};

const sniffer: FormDescription = {
  title: '流量嗅探',
  groups: [
    { title: '选项', fields: [
      toggle('enable', '启用流量嗅探'), toggle('mapping', '强制 DNS 映射'),
      toggle('pureIp', '解析纯 IP 请求', true), toggle('override', '覆盖目标地址', true),
    ] },
    { title: '协议与过滤', fields: [
      field('http', 'HTTP 端口', '80, 8080-8880'), field('tls', 'TLS 端口', '443, 8443'),
      field('quic', 'QUIC 端口', '443, 8443'), field('domains', '强制嗅探域名', '', 'multiline'),
      field('skipDomain', '跳过域名', '*.lan', 'multiline'), field('skipAddress', '跳过地址', '', 'multiline'),
    ] },
  ],
};

const ntp: FormDescription = {
  title: 'NTP',
  groups: [{ title: '时间同步', fields: [
    toggle('enable', '启用 NTP'), field('server', '服务器', 'time.example'),
    field('port', '端口', '123', 'number'), field('interval', '间隔（分钟）', '30', 'number'),
    choice('outbound', '连接方式', ['跟随规则', '直连', '代理选择']), toggle('writeSystem', '同步系统时间'),
  ] }],
};

const onDemand: FormDescription = {
  title: '按需运行',
  groups: [
    { title: '启动条件', fields: [
      toggle('enable', '启用按需运行'), choice('network', '网络类型', ['所有网络', '仅 Wi-Fi', '仅移动网络']),
      field('excluded', '排除 SSID', '办公 Wi-Fi', 'multiline'),
    ] },
  ],
};

const inbounds: FormDescription = {
  title: '入站设置',
  groups: [
    { title: '监听端口', fields: [
      field('mixed', '混合端口', '7890', 'number'), field('http', 'HTTP 端口', '0', 'number'),
      field('socks', 'SOCKS 端口', '0', 'number'), field('redir', 'Redir 端口', '0', 'number'),
      field('tproxy', 'TProxy 端口', '0', 'number'), toggle('allowLan', '允许局域网连接'),
    ] },
    { title: '认证', fields: [toggle('auth', '启用认证'), field('user', '用户名'), field('password', '密码', '', 'secret')] },
    { title: '外部控制器', fields: [field('controller', '监听地址', '127.0.0.1:9090'), field('secret', '密钥', '', 'secret')] },
  ],
};

const coreOptions: FormDescription = {
  title: '连接与内核',
  groups: [
    { title: '连接', fields: [
      toggle('findProcess', '查找进程', true), toggle('autoClose', '切换配置时关闭连接'),
      toggle('proxyOnlyStats', '仅统计代理流量'), toggle('useHosts', '使用 Hosts'),
      field('hosts', 'Hosts', '', 'multiline'), toggle('systemDns', '追加系统 DNS'),
      toggle('tcp', 'TCP 并发', true), toggle('ipv6', 'IPv6', true),
    ] },
    { title: '内核', fields: [
      toggle('unifiedDelay', '统一延迟'), field('testUrl', '测试 URL', 'https://connectivity.example/generate_204', 'url'),
      choice('geoData', 'GeoData 模式', ['标准', '节省内存']),
    ] },
  ],
};

const httpOptions: FormDescription = {
  title: '订阅下载',
  groups: [
    { title: '请求', fields: [
      choice('ua', '订阅 User-Agent', ['默认', 'clash-verge/v2.4.2', 'ClashforWindows/0.19.23', '自定义']),
      field('custom', '自定义 User-Agent'), toggle('tls', '跳过 TLS 验证'),
    ] },
  ],
};

const logOptions: FormDescription = {
  title: '日志设置',
  groups: [{ title: '记录', fields: [
    toggle('capture', '开启日志记录'),
    choice('level', '日志级别', ['INFO', 'DEBUG', 'WARN', 'ERROR', 'SILENT']),
    field('limit', '保留条数', '500', 'number'),
  ] }],
};

const updateOptions: FormDescription = {
  title: '更新',
  groups: [{ title: '更新设置', fields: [
    choice('channel', '更新渠道', ['稳定版', '预览版']), toggle('auto', '自动检查更新', true),
  ] }],
};

const diagnosticsOptions: FormDescription = {
  title: '开发者选项',
  groups: [{ title: '诊断', fields: [
    toggle('showTrace', '显示请求跟踪'), toggle('engineLogs', '内核调试日志'),
    toggle('safe', '安全模式提示'), toggle('hideLayout', '显示布局辅助线'),
  ] }],
};

function startup(platform: UiPlatform): FormDescription {
  return { title: '启动与后台', groups: [
    { title: '启动', fields: [
      toggle('startConnected', '启动时连接'), toggle('lightweight', '轻量模式'),
      field('delay', '自动进入轻量模式（分钟）', '10', 'number'),
      ...(isDesktop(platform) ? [toggle('autoStart', '开机自启动'), toggle('silent', '静默启动'), toggle('keepRunning', '关闭窗口时保持运行', true)] : []),
      ...(platform === 'android' ? [toggle('recent', '从最近任务隐藏'), toggle('notification', '通知中显示停止按钮', true)] : []),
    ] },
  ] };
}

function network(platform: UiPlatform): FormDescription {
  if (isDesktop(platform)) return {
    title: '网络',
    groups: [{ title: '系统代理', fields: [
      toggle('proxy', '启用系统代理'), choice('mode', '代理方式', ['手动代理', 'PAC']),
      field('bypass', '排除域名', 'localhost\n*.lan', 'multiline'),
      ...(platform === 'windows' ? [toggle('uwp', 'UWP 回环')] : []),
      ...(platform === 'macos' ? [toggle('dns', '自动设置系统 DNS', true)] : []),
    ] }],
  };

  return {
    title: '网络',
    groups: [
      { title: 'VPN', fields: [
        toggle('enabled', '启用 VPN', true), toggle('ipv6', 'IPv6', true), toggle('dnsHijack', 'DNS 劫持', true),
        choice('stack', '网络栈', ['系统', 'gVisor', '混合']), field('mtu', 'MTU', '1500', 'number'),
      ] },
      { title: '路由', fields: [
        toggle('bypassPrivate', '绕过局域网', true), field('routes', '路由地址', '', 'multiline'),
        field('excludes', '排除地址', '', 'multiline'),
        ...(platform === 'android' ? [
          toggle('httpProxy', 'VPN HTTP 代理'), field('domains', '排除域名', '', 'multiline'),
          toggle('allowBypass', '允许应用绕过 VPN'),
        ] : []),
      ] },
    ],
    note: 'VPN 参数变更后需要重新连接。',
  };
}

const standard = new Map<string, FormDescription>([
  ['dns', dns], ['tun', tun], ['sniffer', sniffer], ['ntp', ntp], ['on-demand', onDemand], ['inbounds', inbounds],
  ['core-options', coreOptions], ['subscription', httpOptions], ['logging', logOptions], ['updates', updateOptions],
  ['developer', diagnosticsOptions],
]);

export function settingForm(page: string, platform: UiPlatform) {
  if (page === 'startup') return startup(platform);
  if (page === 'network') return network(platform);
  return standard.get(page);
}
