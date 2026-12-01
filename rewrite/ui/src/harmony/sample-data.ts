export type UiPlatform = 'harmony' | 'android' | 'windows' | 'macos' | 'linux' | 'ios' | 'managed-ios' | 'tv';

export function samplePlatform(query: string): UiPlatform {
  const platform = new URLSearchParams(query).get('platform');
  switch (platform) {
    case 'android':
    case 'windows':
    case 'macos':
    case 'linux':
    case 'ios':
    case 'managed-ios':
    case 'tv': return platform;
    default: return 'harmony';
  }
}

export const hasPackages = (platform: UiPlatform) => platform === 'harmony' || platform === 'android';
export const isDesktop = (platform: UiPlatform) => platform === 'windows' || platform === 'macos' || platform === 'linux';
export const hasProcessRules = (platform: UiPlatform) => platform === 'windows' || platform === 'macos';

export type ProfileKind = '订阅' | '文件' | '自定义配置' | '本地代理';
export type Profile = { id: string; name: string; kind: ProfileKind; address: string; used?: string; expires?: string };

export const initialProfiles: Profile[] = [
  { id: 'daily', name: '日常网络', kind: '订阅', address: 'https://daily.example/subscription', used: '18.4 GB / 100 GB', expires: '12 月 31 日' },
  { id: 'work', name: '工作网络', kind: '订阅', address: 'https://work.example/subscription', used: '5.2 GB / 50 GB', expires: '1 月 15 日' },
  { id: 'local', name: '本地调试配置', kind: '自定义配置', address: '' },
];

export type NodeRow = { id: string; name: string; protocol: string; delay: number | null };
export type ProxyGroup = { id: string; profile: string; name: string; behavior: '手动选择' | '自动测速' | '故障转移'; nodes: NodeRow[] };

const eastAsia: NodeRow[] = [
  { id: 'hk', name: '香港 · 中环 01', protocol: 'VLESS', delay: 38 },
  { id: 'jp', name: '日本东京 · 企业专线 · 亚太跨境办公及视频会议优化节点 07', protocol: 'Trojan', delay: 86 },
  { id: 'sg', name: '新加坡 · 樟宜 03', protocol: 'Shadowsocks', delay: 114 },
  { id: 'west', name: '美国 · 西海岸 02', protocol: 'Hysteria2', delay: 267 },
  { id: 'eu', name: '德国 · 法兰克福 04', protocol: 'VLESS', delay: null },
];

const workNodes: NodeRow[] = [
  { id: 'office', name: '香港 · 办公网络 01', protocol: 'VLESS', delay: 46 },
  { id: 'meeting', name: '东京 · 视频会议备用节点 02', protocol: 'Trojan', delay: 91 },
  { id: 'direct', name: '直连', protocol: 'DIRECT', delay: 20 },
];

export const proxyGroups: ProxyGroup[] = [
  { id: 'daily-main', profile: 'daily', name: '代理选择', behavior: '手动选择', nodes: eastAsia },
  { id: 'daily-chat', profile: 'daily', name: '通讯组', behavior: '手动选择', nodes: eastAsia.slice(0, 3) },
  { id: 'daily-auto', profile: 'daily', name: '自动选择', behavior: '自动测速', nodes: eastAsia },
  { id: 'work-chat', profile: 'work', name: '通讯组', behavior: '手动选择', nodes: workNodes },
  { id: 'work-auto', profile: 'work', name: '故障转移', behavior: '故障转移', nodes: workNodes },
];

export type AppEntry = { id: string; name: string; packageName: string; executable: string; color: string };
export const appCatalog: AppEntry[] = [
  { id: 'safari', name: 'Safari', packageName: 'com.example.safari', executable: 'Safari.exe', color: '#1977da' },
  { id: 'wecom', name: '企业微信', packageName: 'com.tencent.wework', executable: 'WXWork.exe', color: '#2974df' },
  { id: 'telegram', name: 'Telegram', packageName: 'org.telegram.messenger', executable: 'Telegram.exe', color: '#187daf' },
  { id: 'firefox', name: 'Firefox', packageName: 'org.mozilla.firefox', executable: 'firefox.exe', color: '#bd4226' },
  { id: 'notes', name: 'Notion', packageName: 'notion.id', executable: 'Notion.exe', color: '#53586b' },
  { id: 'spotify', name: 'Spotify', packageName: 'com.spotify.music', executable: 'Spotify.exe', color: '#19834b' },
  { id: 'teams', name: 'Teams', packageName: 'com.microsoft.teams', executable: 'ms-teams.exe', color: '#5c54b0' },
  { id: 'mail', name: '邮件', packageName: 'com.example.mail', executable: 'Mail.exe', color: '#2863b8' },
];

export type RouteChoice =
  | { kind: 'follow' | 'direct' | 'reject' }
  | { kind: 'group'; group: string };

export type AppRule = { app: AppEntry; route: RouteChoice };
export const initialRules: AppRule[] = appCatalog.slice(0, 3).map((app): AppRule => ({
  app,
  route: app.id === 'wecom' ? { kind: 'direct' } : app.id === 'telegram' ? { kind: 'group', group: 'work-chat' } : { kind: 'follow' },
}));

export type RequestRow = {
  id: string; host: string; app: string; time: string; protocol: string; rule: string;
  group: string; exit: string; upload: string; download: string; source: string; active: boolean;
};

export const requests: RequestRow[] = [
  { id: 'tg', host: 'api.telegram.example', app: 'Telegram', time: '14:26:08', protocol: 'TCP', rule: '应用分流 · 指定策略组', group: '工作网络 › 通讯组', exit: '香港 · 办公网络 01', upload: '916 KB', download: '3.8 MB', source: '工作网络', active: true },
  { id: 'wx', host: 'work.weixin.example', app: '企业微信', time: '14:25:42', protocol: 'TCP', rule: '应用分流 · 直连', group: '直连', exit: '直连', upload: '480 KB', download: '2.7 MB', source: '日常网络', active: true },
  { id: 'sa', host: 'updates.example', app: 'Safari', time: '14:25:11', protocol: 'QUIC', rule: '域名后缀 · example', group: '日常网络 › 代理选择', exit: '香港 · 中环 01', upload: '148 KB', download: '12.4 MB', source: '日常网络', active: false },
  { id: 'no', host: 'workspace.notes.example', app: 'Notion', time: '14:24:39', protocol: 'TCP', rule: '配置规则 · MATCH', group: '日常网络 › 自动选择', exit: '新加坡 · 樟宜 03', upload: '95 KB', download: '726 KB', source: '日常网络', active: true },
  { id: 'fx', host: 'support.example', app: 'Firefox', time: '14:24:15', protocol: 'TCP', rule: '局域网 · 直连', group: '直连', exit: '直连', upload: '26 KB', download: '190 KB', source: '日常网络', active: false },
  { id: 'ma', host: 'mail.example', app: '邮件', time: '14:23:56', protocol: 'TCP', rule: '配置规则 · MATCH', group: '日常网络 › 代理选择', exit: '香港 · 中环 01', upload: '55 KB', download: '1.2 MB', source: '日常网络', active: false },
];

export const sampleYaml = `mode: rule
mixed-port: 7890
allow-lan: false
ipv6: true
dns:
  enable: true
  nameserver:
    - https://dns.example/dns-query
proxy-groups:
  - name: 代理选择
    type: select
    proxies: [DIRECT]
rules:
  - DOMAIN-SUFFIX,example,代理选择
  - MATCH,DIRECT`;
