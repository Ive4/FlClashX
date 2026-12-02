import { isAlias, isMap, isScalar, isSeq, parseDocument, type Document } from 'yaml';

import { builtinMembers } from './profile-groups';
import { parseRule, ruleTypes, type RuleChange, type RuleDocument, type RuleDraft,
  type RuleWorkerReply, type RuleWorkerRequest } from './profile-rules';

let opened: { yaml: Document; content: string; info: RuleDocument } | undefined;

function resolve(doc: Document, value: unknown): unknown { return isAlias(value) ? value.resolve(doc) : value; }

function text(doc: Document, value: unknown): string | undefined {
  const node = resolve(doc, value);
  return isScalar(node) && typeof node.value === 'string' ? node.value : undefined;
}

function sequence(doc: Document, value: unknown): unknown[] {
  const node = resolve(doc, value);
  if (node == null || (isScalar(node) && node.value === null)) return [];
  if (!isSeq(node)) throw new Error('无法读取规则或出站列表，请在 YAML 中检查配置。');
  return node.items;
}

function keys(doc: Document, key: string) {
  const map = resolve(doc, doc.get(key, true));
  return isMap(map) ? map.items.flatMap((item) => text(doc, item.key) ?? []) : [];
}

function readRules(doc: Document, node: unknown) {
  return sequence(doc, node).map((entry, index): RuleDraft => {
    const rule = text(doc, entry);
    if (rule === undefined) throw new Error('规则列表中有非文本条目，请在 YAML 中检查。');
    return { key: index, original: index, text: rule };
  });
}

function open(content: string) {
  const yaml: Document = parseDocument(content, { intAsBigInt: true, logLevel: 'silent' });
  if (yaml.errors.length || (yaml.contents && !isMap(yaml.contents))) throw new Error('无法读取 YAML，请先检查配置。');
  const rules = readRules(yaml, yaml.get('rules', true));
  const subRules = resolve(yaml, yaml.get('sub-rules', true));
  const blocks = isMap(subRules) ? subRules.items.map(({ key, value }) => {
    const name = text(yaml, key);
    if (name === undefined) throw new Error('子规则名称必须是文本。');
    return { name, rules: readRules(yaml, value) };
  }) : [];
  if (subRules != null && !isMap(subRules) && !(isScalar(subRules) && subRules.value === null)) {
    throw new Error('无法读取子规则列表，请在 YAML 中检查配置。');
  }
  const targets = [...new Set([...builtinMembers, ...['proxies', 'proxy-groups'].flatMap((key) =>
    sequence(yaml, yaml.get(key, true)).flatMap((item) => {
      const node = resolve(yaml, item);
      return isMap(node) ? text(yaml, node.get('name', true)) ?? [] : [];
    }))])];
  const info = { rules, targets, providers: keys(yaml, 'rule-providers'), blocks };
  opened = { yaml, content, info };
  return info;
}

function validateRules(rules: RuleDraft[], baseline: RuleDraft[], info: RuleDocument, subRules: Set<string>) {
  const targets = new Set(info.targets);
  const providers = new Set(info.providers);
  for (const [index, rule] of rules.entries()) {
    if (rule.text === baseline[rule.original ?? -1]?.text) continue;
    const input = parseRule(rule.text);
    const invalid = (message: string) => { throw new Error(`第 ${index + 1} 条规则${message}`); };
    if (/[\r\n]/.test(rule.text) || !ruleTypes.includes(input.type) || !input.target
      || (input.type !== 'MATCH' && input.type !== 'SUB-RULE' && !input.match)) {
      invalid('的类型、匹配内容或出站无效。');
    }
    if (input.type === 'SUB-RULE' && rule.text.split(',').length !== 2) invalid('的 SUB-RULE 只接受子规则名称。');
    if (input.type === 'SUB-RULE' ? !subRules.has(input.target) : !targets.has(input.target)) {
      invalid(input.type === 'SUB-RULE' ? '引用的子规则不存在。' : '引用的出站不存在。');
    }
    if (input.type === 'RULE-SET' && !providers.has(input.match)) invalid('引用的规则提供者不存在。');
  }
}

function sameRules(rules: RuleDraft[], baseline: RuleDraft[]) {
  return rules.length === baseline.length && rules.every((rule, index) =>
    rule.original === index && rule.text === baseline[index]?.text);
}

function replaceRules(doc: Document, stored: unknown, rules: RuleDraft[], baseline: RuleDraft[]) {
  const original = sequence(doc, stored);
  const items = rules.map((rule) => {
    const node = original[rule.original ?? -1];
    if (rule.text === baseline[rule.original ?? -1]?.text) return node;
    const updated = isScalar(node) ? node.clone() : null;
    if (isScalar(updated)) {
      updated.value = rule.text.trim();
      return updated;
    }
    return doc.createNode(rule.text.trim());
  });
  const result = isSeq(stored) ? stored : doc.createNode([]);
  if (!isSeq(result)) throw new Error('无法写入规则列表。');
  result.items = items;
  return result;
}

function subRuleTargets(rules: RuleDraft[]) {
  return rules.flatMap(({ text }) => {
    const rule = parseRule(text);
    return rule.type === 'SUB-RULE' ? [rule.target] : [];
  });
}

function renamedRules(rules: RuleDraft[], original: string, name: string) {
  return rules.map((entry) => {
    const rule = parseRule(entry.text);
    if (rule.type !== 'SUB-RULE' || rule.target !== original) return entry;
    return { ...entry, text: entry.text.slice(0, entry.text.lastIndexOf(',') + 1) + name };
  });
}

function validateBlocks(blocks: Map<string, RuleDraft[]>) {
  const dependents = new Map([...blocks.keys()].map((name): [string, string[]] => [name, []]));
  const pending = new Map<string, number>();
  const ready: string[] = [];
  for (const [name, rules] of blocks) {
    const refs = new Set(subRuleTargets(rules));
    for (const ref of refs) {
      const parents = dependents.get(ref);
      if (!parents) throw new Error(`子规则「${name}」引用了不存在的「${ref}」。`);
      parents.push(name);
    }
    pending.set(name, refs.size);
    if (refs.size === 0) ready.push(name);
  }
  for (let done = 0; done < ready.length; done++) {
    for (const parent of dependents.get(ready[done] ?? '') ?? []) {
      const remaining = (pending.get(parent) ?? 0) - 1;
      pending.set(parent, remaining);
      if (remaining === 0) ready.push(parent);
    }
  }
  if (ready.length !== blocks.size) throw new Error('子规则不能循环引用。');
}

function save(change: RuleChange) {
  if (!opened) throw new Error('请重新打开规则编辑器。');
  const { yaml, content, info } = opened;
  const names = new Set(info.blocks.map(({ name }) => name));
  const doc = yaml.clone();
  if (change.kind === 'save') {
    if (sameRules(change.rules, info.rules)) return content;
    validateRules(change.rules, info.rules, info, names);
    doc.set('rules', replaceRules(doc, doc.get('rules', true), change.rules, info.rules));
    return doc.toString({ lineWidth: 0 });
  }

  const stored = doc.get('sub-rules', true);
  const resolved = resolve(doc, stored);
  const section = isMap(stored) ? stored : isMap(resolved) ? resolved.clone() : doc.createNode({});
  if (!isMap(section)) throw new Error('无法写入子规则。');
  if (change.kind === 'removeBlock') {
    const usedByRules = subRuleTargets(info.rules).includes(change.name);
    const usedByBlock = info.blocks.find(({ name, rules }) => name !== change.name && subRuleTargets(rules).includes(change.name));
    if (usedByRules || usedByBlock) throw new Error(usedByBlock ? `子规则「${usedByBlock.name}」仍在引用此项。` : '订阅规则仍在引用此项。');
    section.delete(change.name);
  } else {
    const name = change.name.trim();
    const { original } = change;
    if (!name || /[,\r\n]/.test(name)) throw new Error('请输入子规则名称，名称不能包含逗号或换行。');
    if (name !== original && names.has(name)) throw new Error('子规则名称已存在。');
    const baseline = info.blocks.find((block) => block.name === original)?.rules ?? [];
    if (name === original && sameRules(change.rules, baseline)) return content;
    const rename = original !== null && original !== name;
    const effectiveNames = new Set(names);
    if (original !== null) effectiveNames.delete(original);
    effectiveNames.add(name);
    const effectiveRules = rename ? renamedRules(change.rules, original, name) : change.rules;
    validateRules(effectiveRules, baseline, info, effectiveNames);
    const candidate = new Map<string, RuleDraft[]>();
    for (const block of info.blocks) {
      if (block.name !== original) candidate.set(block.name, rename ? renamedRules(block.rules, original, name) : block.rules);
    }
    candidate.set(name, effectiveRules);
    validateBlocks(candidate);
    if (rename) {
      const main = renamedRules(info.rules, original, name);
      if (!sameRules(main, info.rules)) doc.set('rules', replaceRules(doc, doc.get('rules', true), main, info.rules));
      for (const block of info.blocks) {
        if (block.name === original) continue;
        const rules = candidate.get(block.name);
        if (rules && !sameRules(rules, block.rules)) {
          section.set(block.name, replaceRules(doc, section.get(block.name, true), rules, block.rules));
        }
      }
    }
    const pair = section.items.find((entry) => text(doc, entry.key) === original);
    const updated = replaceRules(doc, pair?.value, effectiveRules, baseline);
    if (pair && isScalar(pair.key)) {
      pair.key.value = name;
      pair.value = updated;
    } else {
      if (original !== null) section.delete(original);
      section.set(name, updated);
    }
  }
  doc.set('sub-rules', section);
  return doc.toString({ lineWidth: 0 });
}

function reply(message: RuleWorkerReply) { globalThis.postMessage(message); }

globalThis.onmessage = ({ data }: MessageEvent<RuleWorkerRequest>) => {
  try {
    if (data.kind === 'open') reply({ kind: 'opened', document: open(data.content) });
    else reply({ kind: 'saved', content: save(data) });
  } catch (error) {
    reply({ kind: 'error', message: error instanceof Error ? error.message : '无法保存规则。' });
  }
};
