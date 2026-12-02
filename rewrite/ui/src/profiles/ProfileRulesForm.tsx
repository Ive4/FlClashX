import { useDeferredValue, useEffect, useMemo, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileDetail } from '../api/generated';
import { Button } from '../components/ui/button';
import { profileSourceError } from '../shell/errors';
import { flagTypes, formatRule, parseRule, ruleTypes, type RuleBlock, type RuleChange, type RuleDocument, type RuleDraft, type RuleFields,
  type RuleWorkerReply, type RuleWorkerRequest } from './profile-rules';

const pageSize = 40;

function RuleFieldsForm({ text, info, block, disabled, onChange }: {
  text: string; info: RuleDocument; block: string | null; disabled: boolean; onChange: (value: string) => void;
}) {
  const [rule, setRule] = useState(() => parseRule(text));
  const [raw, setRaw] = useState(() => !ruleTypes.includes(rule.type) || (rule.type === 'SUB-RULE' && !!rule.match));
  const blocks = info.blocks.flatMap(({ name }) => name === block ? [] : [name]);
  const targets = rule.type === 'SUB-RULE' ? blocks : info.targets;
  const unknownTarget = rule.target && !targets.includes(rule.target);
  function patch(value: Partial<RuleFields>) {
    const updated = { ...rule, ...value };
    setRule(updated);
    onChange(formatRule(updated));
  }
  function toggle(flag: string, checked: boolean) {
    patch({ flags: checked ? [...rule.flags, flag] : rule.flags.filter((value) => value !== flag) });
  }
  return (
    <div className="space-y-2">
      <Button variant="outline" disabled={disabled} onClick={() => setRaw((value) => !value)}>{raw ? '使用表单' : '编辑原始规则'}</Button>
      {raw ? <label className="block space-y-1">
        <span className="ios-detail">原始规则</span>
        <input className="ios-field font-mono" disabled={disabled} spellCheck={false} value={text} onChange={(event) => {
          setRule(parseRule(event.target.value));
          onChange(event.target.value);
        }} />
      </label> : <>
        <label className="block space-y-1">
          <span className="ios-detail">规则类型</span>
          <select className="ios-field" disabled={disabled} value={rule.type} onChange={(event) => {
            const type = event.target.value;
            const newTarget = type === 'SUB-RULE' ? blocks[0] ?? '' : rule.type === 'SUB-RULE' ? 'DIRECT' : rule.target;
            patch({ type, target: newTarget, match: type === 'RULE-SET' || rule.type === 'RULE-SET' || rule.match.includes(',') ? '' : rule.match,
              flags: flagTypes.has(type) ? rule.flags : [] });
          }}>
            {!ruleTypes.includes(rule.type) && <option value={rule.type}>{rule.type || '选择类型'}</option>}
            {ruleTypes.map((type) => <option key={type} value={type}>{type}</option>)}
          </select>
        </label>
        {rule.type !== 'MATCH' && rule.type !== 'SUB-RULE' && (rule.type === 'RULE-SET' ? <label className="block space-y-1">
          <span className="ios-detail">规则提供者</span>
          <select className="ios-field" disabled={disabled} value={rule.match} onChange={(event) => patch({ match: event.target.value })}>
            <option value="">选择规则提供者</option>
            {rule.match && !info.providers.includes(rule.match) && <option value={rule.match}>{rule.match}</option>}
            {info.providers.map((provider) => <option key={provider} value={provider}>{provider}</option>)}
          </select>
        </label> : <label className="block space-y-1">
          <span className="ios-detail">匹配内容</span>
          <input className="ios-field" disabled={disabled} value={rule.match} spellCheck={false}
            onChange={(event) => patch({ match: event.target.value })} />
        </label>)}
        <label className="block space-y-1">
          <span className="ios-detail">{rule.type === 'SUB-RULE' ? '子规则' : '出站'}</span>
          <select className="ios-field" disabled={disabled} value={rule.target} onChange={(event) => patch({ target: event.target.value })}>
            <option value="">{rule.type === 'SUB-RULE' ? '选择子规则' : '选择出站'}</option>
            {unknownTarget && <option value={rule.target}>{rule.target}</option>}
            {targets.map((name) => <option key={name} value={name}>{name}</option>)}
          </select>
        </label>
        {flagTypes.has(rule.type) && <div className="flex flex-wrap gap-3">
          <label className="flex min-h-10 items-center gap-2">
            <input type="checkbox" checked={rule.flags.includes('no-resolve')} disabled={disabled}
              onChange={(event) => toggle('no-resolve', event.target.checked)} />不解析域名
          </label>
          <label className="flex min-h-10 items-center gap-2">
            <input type="checkbox" checked={rule.flags.includes('src')} disabled={disabled}
              onChange={(event) => toggle('src', event.target.checked)} />匹配源地址
          </label>
        </div>}
      </>}
    </div>
  );
}

export function ProfileRulesForm({ detail, client, enabled, onSaved, onBusy, scope }: {
  detail: ProfileDetail; client: AppClient; enabled: boolean; onSaved: () => void; onBusy: (busy: boolean) => void;
  scope: 'rules' | 'subRules';
}) {
  const workerRef = useRef<Worker | null>(null);
  const nextKey = useRef(0);
  const pending = useRef(false);
  const [info, setInfo] = useState<RuleDocument>();
  const [rules, setRules] = useState<RuleDraft[]>([]);
  const [selected, setSelected] = useState<number>();
  const [error, setError] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [search, setSearch] = useState('');
  const [page, setPage] = useState(0);
  const [block, setBlock] = useState<{ original: string | null; name: string }>();
  const deferred = useDeferredValue(search).trim().toLowerCase();
  const results = useMemo(() => rules.flatMap((rule, index) =>
    !deferred || rule.text.toLowerCase().includes(deferred) ? [{ rule, index }] : []), [deferred, rules]);
  const currentPage = Math.min(page, Math.max(0, Math.ceil(results.length / pageSize) - 1));
  const active = rules.find(({ key }) => key === selected);

  useEffect(() => {
    const worker = new Worker(new URL('./profile-rules.worker.ts', import.meta.url), { type: 'module' });
    workerRef.current = worker;
    worker.onmessage = ({ data }: MessageEvent<RuleWorkerReply>) => {
      if (data.kind === 'opened') {
        nextKey.current = data.document.rules.length;
        setInfo(data.document);
        if (scope === 'rules') setRules(data.document.rules);
      } else if (data.kind === 'error') setError(data.message);
    };
    worker.onerror = () => setError('无法读取规则。');
    worker.postMessage({ kind: 'open', content: detail.draft.content } satisfies RuleWorkerRequest);
    return () => { workerRef.current = null; worker.terminate(); };
  }, [detail, scope]);

  function editBlock(item?: RuleBlock) {
    setBlock({ original: item?.name ?? null, name: item?.name ?? '' });
    setRules(item?.rules ?? []);
    nextKey.current = item?.rules.length ?? 0;
    setSelected(undefined);
    setSearch('');
    setPage(0);
    setError(undefined);
  }

  function add(copy?: RuleDraft) {
    const rule = { key: nextKey.current++, original: null, text: copy?.text ?? 'DOMAIN,,DIRECT' };
    const matchAt = rules.findIndex((entry) => parseRule(entry.text).type === 'MATCH');
    const index = copy ? rules.indexOf(copy) + 1 : matchAt < 0 ? rules.length : matchAt;
    setRules((items) => [...items.slice(0, index), rule, ...items.slice(index)]);
    setSelected(rule.key);
    setError(undefined);
    setSearch('');
    setPage(Math.floor(index / pageSize));
  }

  function move(index: number, offset: -1 | 1) {
    const current = rules[index];
    const destination = rules[index + offset];
    if (!current || !destination) return;
    setRules((items) => items.map((item, row) => row === index ? destination : row === index + offset ? current : item));
    setError(undefined);
  }

  function save(change: RuleChange) {
    const worker = workerRef.current;
    if (!enabled || pending.current || !worker || !info) return;
    pending.current = true;
    onBusy(true);
    setSaving(true);
    setError(undefined);
    const finish = () => {
      if (workerRef.current !== worker) return;
      pending.current = false;
      onBusy(false);
      setSaving(false);
    };
    worker.onerror = () => { setError('无法保存规则。'); finish(); };
    worker.onmessage = async ({ data }: MessageEvent<RuleWorkerReply>) => {
      if (data.kind === 'error') { setError(data.message); finish(); return; }
      if (data.kind !== 'saved') return;
      try {
        if (data.content !== detail.draft.content) {
          const result = await client.write({
            requestId: newRequestId(), action: { kind: 'profiles', action: {
              kind: 'saveDraft', id: detail.summary.id, expected: detail.summary.draftRevision,
              draft: { ...detail.draft, content: data.content },
            } },
          });
          if (result.kind !== 'profiles' || result.reply.kind !== 'saveDraft') return;
        }
        if (workerRef.current === worker) onSaved();
      } catch (reason) {
        if (workerRef.current === worker) setError(profileSourceError(reason));
      } finally { finish(); }
    };
    worker.postMessage(change);
  }

  const disabled = !enabled || saving;
  const subRules = scope === 'subRules';
  return (
    <div className="space-y-3">
      <p className="ios-detail wrap-anywhere">{detail.summary.label}</p>
      {info ? subRules && !block ? <>
        <Button variant="outline" disabled={disabled} onClick={() => editBlock()}>新增子规则</Button>
        {info.blocks.length === 0 && <p className="ios-detail">暂无子规则</p>}
        <ul className="m-0 list-none space-y-1 p-0">
          {info.blocks.map((item) => <li key={item.name}>
            <Button variant="plain" className="ios-card w-full justify-start text-start wrap-anywhere"
              disabled={disabled} onClick={() => editBlock(item)}>{item.name}</Button>
          </li>)}
        </ul>
      </> : <>
        {block && <div className="space-y-2">
          <Button variant="plain" disabled={disabled} onClick={() => { setBlock(undefined); setError(undefined); }}>返回子规则列表</Button>
          <label className="block space-y-1">
            <span className="ios-detail">子规则名称</span>
            <input className="ios-field" disabled={disabled} value={block.name}
              onChange={(event) => { setBlock({ ...block, name: event.target.value }); setError(undefined); }} />
          </label>
        </div>}
        <div className="flex flex-wrap items-center gap-2">
          <input className="ios-field min-w-0 flex-1" aria-label="搜索规则" placeholder="搜索规则" value={search}
            onChange={(event) => { setSearch(event.target.value); setPage(0); }} />
          <Button variant="outline" disabled={disabled} onClick={() => add()}>新增规则</Button>
        </div>
        {active && <div className="ios-card space-y-2 p-3">
          <RuleFieldsForm key={active.key} text={active.text} info={info} block={block?.original ?? null} disabled={disabled} onChange={(text) => {
            setRules((items) => items.map((rule) => rule.key === active.key ? { ...rule, text } : rule));
            setError(undefined);
          }} />
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={disabled} onClick={() => add(active)}>复制规则</Button>
            <Button variant="plain" className="text-error" disabled={disabled} onClick={() => {
              setRules((items) => items.filter(({ key }) => key !== active.key)); setSelected(undefined); setError(undefined);
            }}>删除规则</Button>
            <Button variant="plain" disabled={disabled} onClick={() => setSelected(undefined)}>完成编辑</Button>
          </div>
        </div>}
        {results.length === 0 && <p className="ios-detail">{search ? '没有匹配的规则' : '暂无规则'}</p>}
        <ol className="m-0 list-none space-y-1 p-0">
          {results.slice(currentPage * pageSize, (currentPage + 1) * pageSize).map(({ rule, index }) => <li
            key={rule.key} className="ios-card flex min-w-0 flex-wrap items-center justify-between gap-1 px-2">
            <Button variant="plain" aria-pressed={selected === rule.key} className="min-w-0 flex-1 text-left wrap-anywhere"
              disabled={disabled} onClick={() => { setSelected(rule.key); setError(undefined); }}>{rule.text || '空规则'}</Button>
            <div className="flex gap-1">
              <Button variant="plain" aria-label={`上移第 ${index + 1} 条规则`} disabled={disabled || index === 0}
                onClick={() => move(index, -1)}>上移</Button>
              <Button variant="plain" aria-label={`下移第 ${index + 1} 条规则`} disabled={disabled || index + 1 === rules.length}
                onClick={() => move(index, 1)}>下移</Button>
            </div>
          </li>)}
        </ol>
        {results.length > pageSize && <div className="flex items-center justify-between">
          <Button variant="plain" disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>上一页</Button>
          <span className="ios-detail">{currentPage + 1} / {Math.ceil(results.length / pageSize)}</span>
          <Button variant="plain" disabled={(currentPage + 1) * pageSize >= results.length} onClick={() => setPage(currentPage + 1)}>下一页</Button>
        </div>}
        {error && <p role="alert" className="text-error wrap-anywhere">{error}</p>}
        <div className="flex flex-wrap gap-2">
          <Button disabled={disabled} onClick={() => save(block
            ? { kind: 'saveBlock', original: block.original, name: block.name, rules }
            : { kind: 'save', rules })}>{saving ? '正在保存' : block ? '保存子规则' : '保存规则'}</Button>
          {block?.original && <Button variant="plain" className="text-error" disabled={disabled}
            onClick={() => { if (block.original !== null) save({ kind: 'removeBlock', name: block.original }); }}>删除子规则</Button>}
        </div>
      </> : error ? <p role="alert" className="text-error">{error}</p>
        : <p role="status" className="ios-detail">正在读取规则</p>}
    </div>
  );
}
