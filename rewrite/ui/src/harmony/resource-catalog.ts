import { choice, field, toggle, type FieldGroup, type FieldValues } from './view';

export type ResourceItem = { id: string; name: string; detail: string; values: FieldValues };
type ResourcePage = {
  title: string; item: string; items: ResourceItem[]; form: (values: FieldValues) => FieldGroup[]; sync?: boolean;
};

function example(id: string, name: string, detail: string, values: FieldValues = {}): ResourceItem {
  return { id, name, detail, values: { name, ...values } };
}

const nodes: ResourcePage = {
  title: '节点',
  item: '节点',
  items: [
    example('office', '办公节点 01', 'VLESS · node.example:443', { protocol: 'VLESS', server: 'node.example', port: '443' }),
    example('local', '本地代理', 'HTTP · 127.0.0.1:7891', { protocol: 'HTTP', server: '127.0.0.1', port: '7891' }),
  ],
  form: (values) => [
    { title: '节点信息', fields: [
      field('name', '名称'), choice('protocol', '协议', ['HTTP', 'SOCKS5', 'VLESS', 'VMess', 'Trojan', 'Shadowsocks', 'Hysteria2']),
      field('server', '服务器'), field('port', '端口', '443', 'number'),
    ] },
    { title: '认证与连接', fields: [
      ...(values.protocol === 'VLESS' || values.protocol === 'VMess'
        ? [field('uuid', 'UUID')] : [field('user', '用户名'), field('password', '密码', '', 'secret')]),
      toggle('udp', '支持 UDP', true), toggle('tls', 'TLS'),
      choice('dialer', '拨号代理', ['不使用', '代理选择', '通讯组']),
      field('sni', '服务器名称'), field('options', '附加参数', '', 'multiline'),
    ] },
  ],
};

const groups: ResourcePage = {
  title: '策略组',
  item: '策略组',
  items: [
    example('main', '代理选择', '手动选择 · 3 个成员', { type: '手动选择', members: '办公节点 01,本地代理,DIRECT' }),
    example('chat', '通讯组', '自动测速 · 2 个成员', { type: '自动测速', members: '办公节点 01,本地代理' }),
  ],
  form: (values) => [
    { title: '策略', fields: [
      field('name', '名称'), choice('type', '组类型', ['手动选择', '自动测速', '故障转移', '负载均衡']),
      choice('fallback', '兜底出口', ['直连', '拒绝', '代理选择']),
      field('icon', '图标地址', '', 'url'), toggle('hidden', '在代理页隐藏'),
    ] },
    { title: '成员与测速', fields: [
      toggle('includeAll', '自动包含节点'), field('filter', '筛选规则'), field('exclude', '排除规则'),
      ...(values.type === '手动选择' ? [] : [
        field('test', '测速 URL', 'https://connectivity.example/generate_204', 'url'),
        field('interval', '测速间隔（秒）', '300', 'number'),
        field('tolerance', '容差（毫秒）', '50', 'number'), toggle('lazy', '按需测速', true),
      ]),
    ] },
  ],
};

const providerForm = (isRule = false): FieldGroup[] => [
  { title: '来源', fields: [
    field('name', '名称'), choice('type', '类型', ['HTTP', '文件', '内联']),
    field('address', '地址', 'https://provider.example/list.yaml', 'url'), field('path', '文件路径'),
    ...(isRule ? [
      choice('behavior', '行为', ['Domain', 'IP-CIDR', 'Classical']), choice('format', '格式', ['YAML', 'Text', 'MRS']),
    ] : []),
  ] },
  { title: '更新', fields: [
    toggle('auto', '自动更新', true), field('interval', '更新间隔（秒）', '3600', 'number'),
    ...(isRule ? [] : [toggle('health', '启用健康检查'), field('test', '测速 URL', 'https://connectivity.example/generate_204', 'url')]),
  ] },
];

const providers: ResourcePage = {
  title: '代理集', item: '代理集', sync: true,
  items: [example('nodes', '工作节点集', 'HTTP · 9 个节点', { address: 'https://provider.example/work.yaml' })],
  form: () => providerForm(),
};

const ruleSets: ResourcePage = {
  title: '规则集', item: '规则集', sync: true,
  items: [
    example('chat', '通讯规则', 'Domain · YAML', { address: 'https://rules.example/chat.yaml' }),
    example('lan', '局域网', 'IP-CIDR · Text', { behavior: 'IP-CIDR', format: 'Text' }),
  ],
  form: () => providerForm(true),
};

const rules: ResourcePage = {
  title: '规则', item: '规则',
  items: [
    example('match', '域名后缀', 'example › 代理选择', { type: 'DOMAIN-SUFFIX', term: 'example', target: '代理选择' }),
    example('lan', '局域网', '192.168.0.0/16 › 直连', { type: 'IP-CIDR', term: '192.168.0.0/16', target: '直连' }),
    example('fallback', '其他请求', 'MATCH › 直连', { type: 'MATCH', target: '直连' }),
  ],
  form: (values) => [{ title: '匹配', fields: [
    field('name', '备注'),
    choice('type', '规则类型', ['DOMAIN', 'DOMAIN-SUFFIX', 'IP-CIDR', 'RULE-SET', 'MATCH']),
    ...(values.type === 'MATCH' ? [] : values.type === 'RULE-SET'
      ? [choice('ruleSet', '规则集', ['通讯规则', '局域网'])] : [field('term', '匹配内容')]),
    choice('target', '代理策略', ['代理选择', '通讯组', '直连', '拒绝']),
    choice('source', '匹配来源', ['所有配置', '日常网络', '工作网络']),
    ...(values.type === 'IP-CIDR' ? [toggle('noResolve', '不解析域名')] : []),
  ] }],
};

const scripts: ResourcePage = {
  title: '脚本', item: '脚本', sync: true,
  items: [example('script', '办公规则整理', '本地脚本', { source: 'function main(config) {\n  return config;\n}' })],
  form: () => [{ title: '脚本内容', fields: [
    field('name', '名称'), field('address', 'URL', '', 'url'), field('source', 'JavaScript', '', 'multiline'),
  ] }],
};

const filters: ResourcePage = {
  title: '筛选器', item: '筛选器',
  items: [example('asia', '亚太节点', '香港|东京|新加坡', { regex: '香港|东京|新加坡' })],
  form: () => [{ title: '筛选条件', fields: [field('name', '名称'), field('regex', '正则表达式'), toggle('case', '区分大小写')] }],
};

const icons: ResourcePage = {
  title: '图标集', item: '图标集', sync: true,
  items: [example('regions', '地区图标', '24 个图标', { address: 'https://assets.example/region-icons.json' })],
  form: () => [{ title: '图标集来源', fields: [
    field('name', '名称'), field('address', 'URL', '', 'url'),
    field('contents', '图标清单', '', 'multiline'),
  ] }],
};

const userAgents: ResourcePage = {
  title: 'User-Agent 管理', item: 'User-Agent',
  items: [example('default', '默认', 'FlClashX', { agent: 'FlClashX' }), example('compatible', '兼容下载', 'clash-verge/v2.4.2', { agent: 'clash-verge/v2.4.2' })],
  form: () => [{ title: '请求头', fields: [field('name', '名称'), field('agent', 'User-Agent')] }],
};

const geo: ResourcePage = {
  title: '地理数据', item: '地理数据', sync: true,
  items: [
    example('mmdb', 'MMDB', 'IP 地理信息', { address: 'https://geo.example/Country.mmdb' }),
    example('asn', 'ASN', '自治系统信息', { address: 'https://geo.example/ASN.mmdb' }),
    example('geoip', 'GeoIP', 'IP 地址规则集', { address: 'https://geo.example/geoip.dat' }),
    example('geosite', 'GeoSite', '域名规则集', { address: 'https://geo.example/geosite.dat' }),
  ],
  form: () => [{ title: '数据源', fields: [
    field('name', '名称'), field('address', '更新地址', '', 'url'),
    toggle('auto', '自动更新', true), field('interval', '更新间隔（小时）', '24', 'number'),
  ] }],
};

const catalog = new Map<string, ResourcePage>([
  ['proxies', nodes], ['groups', groups], ['providers', providers], ['rule-sets', ruleSets], ['rules', rules],
  ['scripts', scripts], ['filters', filters], ['icons', icons], ['user-agents', userAgents], ['geo', geo],
]);

export function resourcePage(kind: string) {
  return catalog.get(kind);
}
