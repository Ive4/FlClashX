import { isAlias, isMap, isScalar, isSeq, parseDocument, YAMLMap } from 'yaml';
import type { Document } from 'yaml';

import { builtinMembers, groupTypes, type GroupDocument, type GroupWorkerReply, type GroupWorkerRequest, type ProxyGroupDraft } from './profile-groups';
import { ruleTargetIndex } from './profile-rules';

let opened: { document: Document; content: string; info: GroupDocument } | undefined;

function problem(message: string): never { throw new Error(message); }

function resolve(value: unknown, document: Document): unknown {
  return isAlias(value) ? value.resolve(document) : value;
}

function sequence(value: unknown, document: Document): unknown[] {
  const node = resolve(value, document);
  if (node == null || (isScalar(node) && node.value === null)) return [];
  if (!isSeq(node)) return problem('代理组、成员或规则列表格式无效，请在 YAML 编辑器中检查。');
  return node.items;
}

function scalarText(value: unknown, document: Document): string | undefined {
  const item = resolve(value, document);
  return isScalar(item) && typeof item.value === 'string' ? item.value : undefined;
}

function strings(value: unknown, document: Document): string[] {
  return sequence(value, document).map((item) => scalarText(item, document)
    ?? problem('代理组成员名称必须是文本。'));
}

function open(content: string): GroupDocument {
  const document: Document = parseDocument(content, { intAsBigInt: true, logLevel: 'silent' });
  if (document.errors.length || (document.contents && !isMap(document.contents))) {
    return problem('无法读取 YAML，请在 YAML 编辑器中检查配置。');
  }
  const groups = sequence(document.get('proxy-groups', true), document).map((item, index) => {
    if (!isMap(item)) return problem('代理组必须使用名称和类型，请在 YAML 编辑器中检查。');
    const name = scalarText(item.get('name', true), document);
    const type = scalarText(item.get('type', true), document);
    if (!name || !type) return problem('代理组缺少名称或类型，请在 YAML 编辑器中检查。');
    return {
      key: index, original: index, name, type,
      members: strings(item.get('proxies', true), document), providers: strings(item.get('use', true), document),
    };
  });
  const nodes = sequence(document.get('proxies', true), document).flatMap((item) => {
    const node = resolve(item, document);
    const name = isMap(node) && scalarText(node.get('name', true), document);
    return name ? [name] : [];
  });
  const providers = resolve(document.get('proxy-providers', true), document);
  const providerNames = isMap(providers) ? providers.items.flatMap((pair) => {
    const name = scalarText(pair.key, document);
    return name ? [name] : [];
  }) : [];
  const info = { groups, nodes, providers: providerNames };
  opened = { document, content, info };
  return info;
}

function equal<T>(left: T[], right: T[]) {
  return left.length === right.length && left.every((item, index) => item === right[index]);
}

function replaceMembers(document: Document, node: YAMLMap, key: string, names: string[]) {
  const previous = node.get(key, true);
  if (!isSeq(previous)) {
    node.set(key, document.createNode(names));
    return;
  }
  const items = new Map(previous.items.map((item) => [scalarText(item, document), item]));
  previous.items = names.map((name) => items.get(name) ?? document.createNode(name));
}

function rewriteRules(items: unknown[], reference: (name: string) => string) {
  for (const item of items) {
    if (!isScalar(item) || typeof item.value !== 'string') continue;
    const parts = item.value.split(',');
    const type = parts[0]?.trim().toUpperCase();
    if (type === 'SUB-RULE') continue;
    const index = ruleTargetIndex(type ?? '', parts.length);
    const part = index > 0 ? parts[index] : undefined;
    if (!part) continue;
    const target = reference(part.trim());
    if (target !== part.trim()) item.value = parts.map((value, offset) => offset === index ? value.replace(part.trim(), target) : value).join(',');
  }
}

function ensureNoCycles(groups: ProxyGroupDraft[]) {
  const byName = new Map(groups.map((group) => [group.name, group]));
  const connections = new Map(groups.map((group) => [group.name, 0]));
  for (const group of groups) for (const name of group.members) {
    const incoming = connections.get(name);
    if (incoming !== undefined) connections.set(name, incoming + 1);
  }
  const seeds = groups.filter((group) => connections.get(group.name) === 0);
  for (const group of seeds) for (const name of group.members) {
    const incoming = connections.get(name);
    if (incoming === undefined) continue;
    connections.set(name, incoming - 1);
    if (incoming === 1) {
      const item = byName.get(name);
      if (item) seeds.push(item);
    }
  }
  if (seeds.length !== groups.length) problem('代理组成员存在循环引用，请移除互相引用的成员。');
}

function save(groups: ProxyGroupDraft[]): string {
  if (!opened) return problem('请重新读取配置。');
  const { document: base, content, info } = opened;
  const document = base.clone();
  const used = new Set([...builtinMembers, ...info.nodes]);
  const changes = new Map<string, string>();
  const originalNames = new Set(info.groups.map(({ name }) => name));
  for (const group of groups) {
    group.name = group.name.trim();
    if (!group.name || /[,\r\n\u0000-\u001f\u007f]/.test(group.name)) problem('请输入有效的代理组名称。');
    if (used.has(group.name)) problem(`名称「${group.name}」已被使用。`);
    used.add(group.name);
    const old = info.groups[group.original ?? -1];
    if ((!old || group.type !== old.type) && !groupTypes.some(({ value }) => value === group.type)) {
      problem('请选择支持的代理组类型。');
    }
    if (old && group.key === old.key && group.name !== old.name) changes.set(old.name, group.name);
  }
  const reference = (name: string) => {
    if (changes.has(name)) return changes.get(name) ?? name;
    if (originalNames.has(name) && !used.has(name)) return problem(`代理组「${name}」仍被成员或规则引用，请先移除引用。`);
    return name;
  };
  for (const group of groups) group.members = group.members.map(reference);
  ensureNoCycles(groups);
  const unchanged = groups.length === info.groups.length && groups.every((group, index) => {
    const old = info.groups[index];
    return old && group.key === old.key && group.name === old.name && group.type === old.type
      && equal(group.members, old.members) && equal(group.providers, old.providers);
  });
  if (unchanged) return content;

  const current = document.get('proxy-groups', true);
  const originals = sequence(current, document);
  const groupNodes = groups.map((group) => {
    const candidate = originals[group.original ?? -1];
    const cloned = isMap(candidate) ? candidate.clone() : null;
    const node = isMap(cloned) ? cloned : new YAMLMap(document.schema);
    const old = info.groups[group.original ?? -1];
    if (!old || group.name !== old.name) node.set('name', group.name);
    if (!old || group.type !== old.type) node.set('type', group.type);
    if (old && group.key !== old.key) delete node.anchor;
    if (!old || !equal(group.members, old.members)) replaceMembers(document, node, 'proxies', group.members);
    if ((!old || !equal(group.providers, old.providers)) && group.providers.length) replaceMembers(document, node, 'use', group.providers);
    if (old?.providers.length && !group.providers.length) node.delete('use');
    if (old && !equal(group.providers, old.providers)) {
      const positions = node.get('use-position', true);
      if (isMap(positions)) {
        const retained = new Set(group.providers);
        for (const provider of old.providers) if (!retained.has(provider)) positions.delete(provider);
      }
    }
    for (const key of ['default-selected', 'empty-fallback']) {
      const name = scalarText(node.get(key, true), document);
      if (name && reference(name) !== name) node.set(key, reference(name));
    }
    return node;
  });
  if (isSeq(current)) current.items = groupNodes;
  else document.set('proxy-groups', document.createNode(groupNodes));
  rewriteRules(sequence(document.get('rules', true), document), reference);
  const subRules = resolve(document.get('sub-rules', true), document);
  if (isMap(subRules)) subRules.items.forEach(({ value }) => rewriteRules(sequence(value, document), reference));
  return document.toString({ lineWidth: 0 });
}

function reply(message: GroupWorkerReply) { globalThis.postMessage(message); }

globalThis.onmessage = ({ data }: MessageEvent<GroupWorkerRequest>) => {
  try {
    if (data.kind === 'open') reply({ kind: 'opened', document: open(data.content) });
    else reply({ kind: 'saved', content: save(data.groups) });
  } catch (error) {
    reply({ kind: 'error', message: error instanceof Error ? error.message : '无法编辑代理组。' });
  }
};
