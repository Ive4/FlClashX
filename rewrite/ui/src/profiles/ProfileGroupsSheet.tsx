import { useEffect, useMemo, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileDetail } from '../api/generated';
import { Button } from '../components/ui/button';
import { profileSourceError } from '../shell/errors';
import { builtinMembers, groupTypes, type GroupDocument, type GroupWorkerReply, type GroupWorkerRequest, type ProxyGroupDraft } from './profile-groups';

function move<T>(items: T[], index: number, direction: -1 | 1): T[] {
  const target = index + direction;
  if (target < 0 || target >= items.length) return items;
  return items.map((item, offset) => offset === target ? items[index]! : offset === index ? items[target]! : item);
}

function MemberList({ label, items, options, disabled, onChange }: {
  label: string; items: string[]; options: string[]; disabled: boolean; onChange: (items: string[]) => void;
}) {
  return (
    <fieldset className="space-y-2" disabled={disabled}>
      <legend className="ios-detail">{label}</legend>
      <ol className="m-0 list-none space-y-1 p-0">
        {items.map((name, index) => <li className="flex flex-wrap items-center justify-between gap-1" key={`${index}:${name}`}>
          <span className="min-w-0 wrap-anywhere">{name}</span>
          <div className="flex flex-wrap gap-1">
            <Button variant="plain" aria-label={`上移 ${name}`} disabled={index === 0} onClick={() => onChange(move(items, index, -1))}>上移</Button>
            <Button variant="plain" aria-label={`下移 ${name}`} disabled={index + 1 === items.length} onClick={() => onChange(move(items, index, 1))}>下移</Button>
            <Button variant="plain" aria-label={`移除 ${name}`} onClick={() => onChange(items.filter((_, offset) => offset !== index))}>移除</Button>
          </div>
        </li>)}
      </ol>
      <select className="ios-field" aria-label={`添加${label}`} value="" disabled={options.length === 0}
        onChange={(event) => { if (event.target.value) onChange([...items, event.target.value]); }}>
        <option value="">添加{label}</option>
        {options.map((option) => <option value={option} key={option}>{option}</option>)}
      </select>
    </fieldset>
  );
}

export function GroupsForm({ client, enabled, detail, onSaved, onBusy }: {
  client: AppClient; enabled: boolean; detail: ProfileDetail; onSaved: () => void; onBusy: (busy: boolean) => void;
}) {
  const parser = useRef<Worker | null>(null);
  const identity = useRef(0);
  const busy = useRef(false);
  const [info, setInfo] = useState<GroupDocument>();
  const [groups, setGroups] = useState<ProxyGroupDraft[]>([]);
  const [selected, setSelected] = useState<number>();
  const [error, setError] = useState<string>();
  const [saving, setSaving] = useState(false);
  const active = groups.find(({ key }) => key === selected);

  useEffect(() => {
    const worker = new Worker(new URL('./profile-groups.worker.ts', import.meta.url), { type: 'module' });
    parser.current = worker;
    worker.onmessage = ({ data }: MessageEvent<GroupWorkerReply>) => {
      if (data.kind === 'opened') {
        identity.current = data.document.groups.length;
        setInfo(data.document);
        setGroups(data.document.groups);
        return;
      }
      if (data.kind === 'error') setError(data.message);
    };
    worker.onerror = () => setError('无法读取代理组。');
    worker.postMessage({ kind: 'open', content: detail.draft.content } satisfies GroupWorkerRequest);
    return () => { parser.current = null; worker.terminate(); };
  }, [detail]);

  function update(patch: Partial<ProxyGroupDraft>) {
    setGroups((items) => items.map((group) => group.key === selected ? { ...group, ...patch } : group));
    setError(undefined);
  }

  function add(duplicate?: ProxyGroupDraft) {
    const key = identity.current++;
    const names = new Set([...groups.map((group) => group.name), ...(info?.nodes ?? [])]);
    const name = duplicate ? `${duplicate.name} 副本` : '新代理组';
    let available = name;
    for (let suffix = 2; names.has(available); suffix++) available = `${name} ${suffix}`;
    const group = duplicate ? { ...duplicate, name: available, key }
      : { original: null, name: available, key, type: 'select', members: ['DIRECT'], providers: [] };
    setGroups((items) => [...items, group]);
    setSelected(key);
    setError(undefined);
  }

  function submit() {
    const worker = parser.current;
    if (!enabled || busy.current || !worker || !info) return;
    busy.current = true;
    setSaving(true);
    onBusy(true);
    setError(undefined);
    const finish = () => {
      if (parser.current !== worker) return;
      busy.current = false;
      setSaving(false);
      onBusy(false);
    };
    worker.onerror = () => { setError('无法保存代理组。'); finish(); };
    worker.onmessage = async ({ data }: MessageEvent<GroupWorkerReply>) => {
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
        if (parser.current === worker) onSaved();
      } catch (reason) {
        if (parser.current === worker) setError(profileSourceError(reason));
      } finally { finish(); }
    };
    worker.postMessage({ kind: 'save', groups } satisfies GroupWorkerRequest);
  }

  const disabled = !enabled || saving;
  const memberOptions = useMemo(() => {
    const existing = new Set(active?.members);
    const otherGroups = groups.filter((group) => group.key !== selected).map(({ name }) => name);
    return [...new Set([...builtinMembers, ...(info?.nodes ?? []), ...otherGroups])].filter((name) => name && !existing.has(name));
  }, [active?.members, groups, info?.nodes, selected]);
  const providerOptions = useMemo(() => {
    const existing = new Set(active?.providers);
    return info?.providers.filter((name) => !existing.has(name)) ?? [];
  }, [active?.providers, info?.providers]);
  return (
    <div className="space-y-3">
      <p className="ios-detail wrap-anywhere">{detail.summary.label}</p>
      {info ? <>
        <ul className="m-0 list-none space-y-1 p-0">
          {groups.map((group, index) => <li className="flex flex-wrap items-center justify-between gap-1" key={group.key}>
            <Button variant="plain" disabled={disabled} aria-pressed={selected === group.key}
              onClick={() => { setSelected(group.key); setError(undefined); }}>{group.name || '未命名代理组'}</Button>
            <div className="flex flex-wrap gap-1">
              <Button variant="plain" aria-label={`上移代理组 ${group.name}`} disabled={disabled || index === 0}
                onClick={() => { setGroups(move(groups, index, -1)); setError(undefined); }}>上移</Button>
              <Button variant="plain" aria-label={`下移代理组 ${group.name}`} disabled={disabled || index + 1 === groups.length}
                onClick={() => { setGroups(move(groups, index, 1)); setError(undefined); }}>下移</Button>
            </div>
          </li>)}
        </ul>
        <Button variant="outline" disabled={disabled} onClick={() => add()}>新增代理组</Button>
        {active && <div className="ios-card space-y-3 p-3">
          <label className="block space-y-2">
            <span className="ios-detail">代理组名称</span>
            <input className="ios-field" value={active.name} disabled={disabled} onChange={(event) => update({ name: event.target.value })} />
          </label>
          <label className="block space-y-2">
            <span className="ios-detail">代理组类型</span>
            <select className="ios-field" value={active.type} disabled={disabled} onChange={(event) => update({ type: event.target.value })}>
              {!groupTypes.some(({ value }) => value === active.type) && <option value={active.type}>{active.type}</option>}
              {groupTypes.map(({ value, label }) => <option value={value} key={value}>{label}</option>)}
            </select>
          </label>
          <MemberList label="成员" items={active.members} options={memberOptions} disabled={disabled} onChange={(members) => update({ members })} />
          {(active.providers.length > 0 || providerOptions.length > 0) && <MemberList label="代理提供者" items={active.providers}
            options={providerOptions} disabled={disabled} onChange={(providers) => update({ providers })} />}
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={disabled} onClick={() => add(active)}>复制代理组</Button>
            <Button variant="plain" className="text-error" disabled={disabled} onClick={() => {
              setGroups((items) => items.filter(({ key }) => key !== active.key)); setSelected(undefined); setError(undefined);
            }}>删除代理组</Button>
          </div>
        </div>}
        <Button disabled={disabled} onClick={submit}>{saving ? '正在保存' : '保存代理组'}</Button>
      </> : !error && <p role="status" className="ios-detail">正在读取代理组</p>}
      {error && <p role="alert" className="text-error wrap-anywhere">{error}</p>}
    </div>
  );
}

