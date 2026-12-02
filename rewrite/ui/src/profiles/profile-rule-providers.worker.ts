import { isAlias, isMap, isScalar, isSeq, parseDocument, type Document, type YAMLMap } from 'yaml';

import { isProviderBehavior, isProviderFormat, type RuleProviderDraft, type RuleProviderEntry,
  type RuleProviderReply, type RuleProviderRequest } from './profile-rule-providers';

let opened: { doc: Document; content: string } | undefined;

function resolve(doc: Document, value: unknown): unknown {
  return isAlias(value) ? value.resolve(doc) : value;
}

function mapping(doc: Document, value: unknown): YAMLMap | undefined {
  const node = resolve(doc, value);
  return isMap(node) ? node : undefined;
}

function string(doc: Document, value: unknown): string | undefined {
  const node = resolve(doc, value);
  return isScalar(node) && typeof node.value === 'string' ? node.value : undefined;
}

function writableMap(doc: Document, value: unknown) {
  if (isMap(value)) return value;
  const current = mapping(doc, value);
  const copy = current?.clone() ?? doc.createNode({});
  if (!isMap(copy)) throw new Error('无法写入规则提供者。');
  if (current) delete copy.anchor;
  return copy;
}

function readProvider(doc: Document, name: string, node: unknown): RuleProviderEntry {
  const item = mapping(doc, node);
  const field = (key: string) => string(doc, item?.get(key, true));
  const kind = field('type');
  const behavior = field('behavior');
  const format = field('format') ?? 'auto';
  if (kind === 'http' && isProviderBehavior(behavior) && isProviderFormat(format)) {
    const intervalValue = resolve(doc, item?.get('interval', true));
    const interval = isScalar(intervalValue) && typeof intervalValue.value === 'bigint' ? intervalValue.value.toString() : '';
    return { name, source: { kind, behavior, format, interval, url: field('url') ?? '', proxy: field('proxy') ?? '' } };
  }
  if (kind === 'file' && behavior === 'ipcidr' && format === 'text'
    && item?.items.every(({ key }) => ['type', 'behavior', 'format', 'path'].includes(string(doc, key) ?? ''))) {
    return { name, source: { kind, path: field('path') ?? '' } };
  }
  if (kind === 'inline' && isProviderBehavior(behavior)) {
    const payload = resolve(doc, item?.get('payload', true));
    if (isSeq(payload)) {
      const lines = payload.items.map((entry) => string(doc, entry));
      if (lines.every((line) => line !== undefined && !/[\r\n]/.test(line))) {
        return { name, source: { kind, behavior, payload: lines.join('\n') } };
      }
    }
  }
  return { name, source: { kind: 'unsupported' } };
}

function read(content: string) {
  const doc: Document = parseDocument(content, { intAsBigInt: true, logLevel: 'silent' });
  if (doc.errors.length || (doc.contents && !isMap(doc.contents))) throw new Error('无法读取 YAML，请先检查配置。');
  const node = resolve(doc, doc.get('rule-providers', true));
  if (node != null && !isMap(node) && !(isScalar(node) && node.value === null)) {
    throw new Error('规则提供者列表必须是 YAML 映射。');
  }
  const providers = isMap(node) ? node.items.map(({ key, value }) => {
    const name = string(doc, key);
    if (name === undefined) throw new Error('规则提供者名称必须是文本。');
    return readProvider(doc, name, value);
  }) : [];
  opened = { doc, content };
  return providers;
}

function updateScalars(doc: Document, value: unknown, update: (text: string) => string): { value: unknown; changed: boolean } {
  const before = string(doc, value);
  if (before !== undefined) {
    const after = update(before);
    if (before === after) return { value, changed: false };
    if (isScalar(value)) {
      value.value = after;
      return { value, changed: true };
    }
    return { value: doc.createNode(after), changed: true };
  }
  const resolved = resolve(doc, value);
  if (!isSeq(resolved)) return { value, changed: false };
  const sequence = isSeq(value) ? value : resolved.clone();
  const items = sequence.items.map((item) => updateScalars(doc, item, update));
  if (!items.some(({ changed }) => changed)) return { value, changed: false };
  if (sequence !== value) delete sequence.anchor;
  sequence.items = items.map((item) => item.value);
  return { value: sequence, changed: true };
}

function rewriteReferences(doc: Document, original: string, next?: string) {
  function rename(name: string) {
    if (name.trim() !== original) return name;
    if (next === undefined) throw new Error('规则或 DNS 设置仍在引用此提供者。');
    return name.replace(original, () => next);
  }
  function rule(line: string) {
    if (/^\s*RULE-SET\s*,/i.test(line)) {
      return line.replace(/^(\s*RULE-SET\s*,)([^,]+)/i, (_, kind: string, name: string) => kind + rename(name));
    }
    if (/^\s*(?:AND|OR|NOT)\s*,/i.test(line)) {
      return line.replace(/(\(\s*RULE-SET\s*,)([^,()]+)/gi, (_, kind: string, name: string) => kind + rename(name));
    }
    return line;
  }
  function ruleSet(line: string) {
    return line.replace(/^(\s*rule-set:)([^:]+)/i, (_, kind: string, names: string) =>
      kind + names.split(',').map(rename).join(','));
  }
  function field(map: YAMLMap, name: string, update: (text: string) => string) {
    const previous = map.get(name, true);
    const changed = updateScalars(doc, previous, update);
    if (previous !== changed.value) map.set(name, changed.value);
  }
  const root = doc.contents;
  if (!isMap(root)) return;
  field(root, 'rules', rule);
  const subRules = mapping(doc, root.get('sub-rules', true));
  for (const pair of subRules?.items ?? []) pair.value = updateScalars(doc, pair.value, rule).value;
  const dns = mapping(doc, root.get('dns', true));
  if (dns) {
    for (const key of ['nameserver-policy', 'proxy-server-nameserver-policy']) {
      const policies = mapping(doc, dns.get(key, true));
      if (!policies) continue;
      const names = new Set<string>();
      for (const pair of policies.items) {
        const before = string(doc, pair.key);
        if (before === undefined) continue;
        const after = ruleSet(before);
        if (names.has(after)) throw new Error('重命名会产生重复的 DNS 规则。');
        names.add(after);
        if (before !== after) {
          if (isScalar(pair.key)) pair.key.value = after;
          else pair.key = doc.createNode(after);
        }
      }
    }
    const fakeIp = string(doc, dns.get('fake-ip-filter-mode', true)) === 'rule' ? rule : ruleSet;
    field(dns, 'fake-ip-filter', fakeIp);
    const fallback = mapping(doc, dns.get('fallback-filter', true));
    if (fallback) for (const key of ['domain', 'ipcidr']) field(fallback, key, ruleSet);
  }
  for (const [section, keys] of [
    ['tun', ['route-address-set', 'route-exclude-address-set']],
    ['sniffer', ['force-domain', 'skip-domain', 'skip-src-address', 'skip-dst-address']],
  ] as const) {
    const group = mapping(doc, root.get(section, true));
    if (group) for (const key of keys) field(group, key, ruleSet);
  }
}

function writeProvider(doc: Document, previous: unknown, { name, source }: RuleProviderDraft) {
  const item = writableMap(doc, previous);
  const active = string(doc, item.get('type', true));
  function set(key: string, value: string | bigint | string[] | undefined) {
    const prior = item.get(key, true);
    if (value === undefined) item.delete(key);
    else if (Array.isArray(value) && isSeq(prior)) {
      const previous = new Map<string, unknown[]>();
      for (const node of prior.items) {
        const line = string(doc, node);
        if (line === undefined) continue;
        const matches = previous.get(line);
        if (matches) matches.push(node);
        else previous.set(line, [node]);
      }
      prior.items = value.map((line) => previous.get(line)?.shift() ?? doc.createNode(line));
    } else if (isScalar(prior) && typeof prior.value === typeof value) {
      prior.value = value;
    } else {
      item.set(key, doc.createNode(value));
    }
  }
  if (active && active !== source.kind) {
    for (const key of ['url', 'interval', 'path', 'proxy', 'header', 'payload', 'format']) item.delete(key);
  }
  set('type', source.kind);
  set('behavior', source.kind === 'file' ? 'ipcidr' : source.behavior);
  switch (source.kind) {
    case 'file':
      if (new TextEncoder().encode(name).length > 128) throw new Error('本地规则提供者名称不能超过 128 字节。');
      set('format', 'text');
      set('path', source.path || './rules.txt');
      break;
    case 'inline': {
      const lines = source.payload.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
      if (!lines.length) throw new Error('请输入至少一条内联规则。');
      set('payload', lines);
      break;
    }
    case 'http': {
      const url = source.url.trim();
      if (!/^https?:\/\//i.test(url) || !URL.canParse(url)) throw new Error('请输入有效的 HTTP 或 HTTPS 地址。');
      const interval = source.interval.trim();
      if (interval && (!/^\d{1,20}$/.test(interval) || BigInt(interval) > 18_446_744_073_709_551_615n)) {
        throw new Error('更新间隔须为不小于 0 的整数秒数。');
      }
      if (source.format === 'mrs' && source.behavior === 'classical') throw new Error('MRS 格式支持域名和 IP 网段规则。');
      set('format', source.format === 'auto' ? undefined : source.format);
      set('url', url);
      set('interval', interval ? BigInt(interval) : undefined);
      set('proxy', source.proxy.trim() || undefined);
      break;
    }
  }
  return item;
}

function save(request: Exclude<RuleProviderRequest, { kind: 'open' }>) {
  if (!opened) throw new Error('请重新打开规则提供者编辑器。');
  const doc = opened.doc.clone();
  const section = writableMap(doc, doc.get('rule-providers', true));
  if (request.kind === 'remove') {
    rewriteReferences(doc, request.name);
    section.delete(request.name);
  } else {
    const { original, draft } = request;
    const name = draft.name.trim();
    if (!name || (name !== original && /[,():\r\n]/.test(name))) {
      throw new Error('请输入规则提供者名称，名称不能包含逗号、括号、冒号或换行。');
    }
    const pair = section.items.find(({ key }) => string(doc, key) === original);
    if (original !== name && section.has(name)) throw new Error('规则提供者名称已存在。');
    if (pair && original === name && JSON.stringify(readProvider(doc, name, pair.value).source) === JSON.stringify(draft.source)) {
      return opened.content;
    }
    const item = writeProvider(doc, pair?.value, { ...draft, name });
    if (original !== null && original !== name) rewriteReferences(doc, original, name);
    if (pair && isScalar(pair.key)) {
      pair.key.value = name;
      pair.value = item;
    } else {
      if (original !== null) section.delete(original);
      section.set(name, item);
    }
  }
  doc.set('rule-providers', section);
  return doc.toString({ lineWidth: 0 });
}

function reply(message: RuleProviderReply) { globalThis.postMessage(message); }

globalThis.onmessage = ({ data }: MessageEvent<RuleProviderRequest>) => {
  try {
    if (data.kind === 'open') reply({ kind: 'opened', providers: read(data.content) });
    else reply({ kind: 'saved', content: save(data) });
  } catch (error) {
    reply({ kind: 'error', message: error instanceof Error ? error.message : '无法保存规则提供者。' });
  }
};
