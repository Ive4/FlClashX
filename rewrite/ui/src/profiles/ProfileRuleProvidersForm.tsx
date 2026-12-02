import { useEffect, useRef, useState } from 'react';

import { newRequestId, type AppClient } from '../api/bridge';
import type { ProfileDetail } from '../api/generated';
import { Button } from '../components/ui/button';
import { profileSourceError } from '../shell/errors';
import { authorizeRuleProvider } from './authorize-rule-provider';
import { behaviors, formats, isProviderBehavior, isProviderFormat, newProvider, type RuleProviderDraft,
  type RuleProviderEntry, type RuleProviderReply, type RuleProviderRequest } from './profile-rule-providers';

const sourceLabels = { http: '远程地址', inline: '内联规则', file: '本地文件', unsupported: '其他 YAML 类型' };
const behaviorLabels = { domain: '域名', ipcidr: 'IP 网段', classical: '通用规则' };

function ProviderFields({ source, onChange, disabled }: {
  source: RuleProviderDraft['source']; onChange: (source: RuleProviderDraft['source']) => void; disabled: boolean;
}) {
  return (
    <fieldset className="space-y-2" disabled={disabled}>
      <label className="block space-y-1">
        <span className="ios-detail">来源类型</span>
        <select className="ios-field" value={source.kind} onChange={({ target }) => {
          if (target.value === 'http' || target.value === 'file' || target.value === 'inline') onChange(newProvider(target.value));
        }}>
          <option value="inline">{sourceLabels.inline}</option>
          <option value="http">{sourceLabels.http}</option>
          <option value="file">{sourceLabels.file}</option>
        </select>
      </label>
      {source.kind !== 'file' && <label className="block space-y-1">
        <span className="ios-detail">规则类型</span>
        <select className="ios-field" value={source.behavior} onChange={({ target }) => {
          if (isProviderBehavior(target.value)) onChange({ ...source, behavior: target.value });
        }}>
          {behaviors.map((behavior) => <option value={behavior} key={behavior}>{behaviorLabels[behavior]}</option>)}
        </select>
      </label>}
      {source.kind === 'inline' && <label className="block space-y-1">
        <span className="ios-detail">规则内容（每行一条）</span>
        <textarea rows={5} className="ios-field resize-y font-mono" value={source.payload} spellCheck={false}
          onChange={({ target }) => onChange({ ...source, payload: target.value })} />
      </label>}
      {source.kind === 'http' && <>
        <label className="block space-y-1">
          <span className="ios-detail">规则地址</span>
          <input className="ios-field" type="url" value={source.url} spellCheck={false} autoComplete="off"
            onChange={({ target }) => onChange({ ...source, url: target.value })} />
        </label>
        <label className="block space-y-1">
          <span className="ios-detail">文件格式</span>
          <select className="ios-field" value={source.format} onChange={({ target }) => {
            if (isProviderFormat(target.value)) onChange({ ...source, format: target.value });
          }}>
            {formats.map((format) => <option value={format} key={format}>{format === 'auto' ? '自动' : format.toUpperCase()}</option>)}
          </select>
        </label>
        <label className="block space-y-1">
          <span className="ios-detail">更新间隔（秒，0 表示关闭）</span>
          <input className="ios-field" inputMode="numeric" value={source.interval}
            onChange={({ target }) => onChange({ ...source, interval: target.value })} />
        </label>
        <label className="block space-y-1">
          <span className="ios-detail">下载出站（可选）</span>
          <input className="ios-field" value={source.proxy} spellCheck={false}
            onChange={({ target }) => onChange({ ...source, proxy: target.value })} />
        </label>
        <p className="ios-detail">连接后，在订阅切换面板应用远程规则。</p>
      </>}
    </fieldset>
  );
}

export function ProfileRuleProvidersForm({ detail, client, enabled, onSaved, onBusy }: {
  detail: ProfileDetail; client: AppClient; enabled: boolean; onSaved: () => void; onBusy: (busy: boolean) => void;
}) {
  const worker = useRef<Worker | null>(null);
  const inFlight = useRef(false);
  const [providers, setProviders] = useState<RuleProviderEntry[]>();
  const [editing, setEditing] = useState<{ original: string | null; draft: RuleProviderEntry }>();
  const [busy, setBusy] = useState<'saving' | 'authorizing'>();
  const [error, setError] = useState<string>();
  const [confirmDelete, setConfirmDelete] = useState(false);
  const canGrant = !!(window as Window & { __FLCLASH_VIEWER__?: string }).__FLCLASH_VIEWER__;

  useEffect(() => {
    const nextWorker = new Worker(new URL('./profile-rule-providers.worker.ts', import.meta.url), { type: 'module' });
    worker.current = nextWorker;
    nextWorker.onmessage = ({ data }: MessageEvent<RuleProviderReply>) => {
      if (data.kind === 'opened') setProviders(data.providers);
      if (data.kind === 'error') setError(data.message);
    };
    nextWorker.onerror = () => setError('无法读取规则提供者。');
    nextWorker.postMessage({ kind: 'open', content: detail.draft.content } satisfies RuleProviderRequest);
    return () => {
      worker.current = null;
      nextWorker.terminate();
    };
  }, [detail, client]);

  function openEditor(entry?: RuleProviderEntry) {
    setEditing({ original: entry?.name ?? null, draft: entry ?? { name: '', source: newProvider('inline') } });
    setConfirmDelete(false);
    setError(undefined);
  }

  function update(draft: RuleProviderEntry) {
    setEditing((current) => current && { ...current, draft });
    setError(undefined);
    setConfirmDelete(false);
  }

  function begin(operation: 'saving' | 'authorizing') {
    const active = worker.current;
    if (!enabled || inFlight.current || !active) return;
    inFlight.current = true;
    setBusy(operation);
    onBusy(true);
    setError(undefined);
    return active;
  }

  function finish(active: Worker) {
    if (worker.current !== active) return;
    inFlight.current = false;
    setBusy(undefined);
    onBusy(false);
  }

  function save(change: Exclude<RuleProviderRequest, { kind: 'open' }>) {
    const active = begin('saving');
    if (!active) return;
    active.onerror = () => { setError('无法保存规则提供者。'); finish(active); };
    active.onmessage = async ({ data }: MessageEvent<RuleProviderReply>) => {
      if (data.kind === 'error') { setError(data.message); finish(active); return; }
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
        if (worker.current === active) onSaved();
      } catch (reason) {
        if (worker.current === active) setError(profileSourceError(reason));
      } finally {
        finish(active);
      }
    };
    active.postMessage(change);
  }

  async function attach(name: string) {
    const active = begin('authorizing');
    if (!active) return;
    const current = () => worker.current === active;
    const target = { id: detail.summary.id, expected: detail.summary.draftRevision, provider: name };
    try {
      if (await authorizeRuleProvider(client, target, current)) onSaved();
    } catch (reason) {
      if (current()) setError(profileSourceError(reason));
    } finally {
      finish(active);
    }
  }

  const disabled = !enabled || !!busy;
  const draft = editing?.draft;
  const original = providers?.find((entry) => entry.name === editing?.original);
  const unchanged = !!draft && !!original && original.name === draft.name && original.source.kind === 'file'
    && draft.source.kind === 'file' && original.source.path === draft.source.path;
  const approved = detail.draft.resources.find((resource) => resource.kind === 'ruleProvider'
    && resource.provider.sourceId === detail.summary.id)?.provider.name;
  return (
    <div className="space-y-3">
      <p className="ios-detail wrap-anywhere">{detail.summary.label}</p>
      {providers && !editing && <>
        <Button variant="outline" disabled={disabled} onClick={() => openEditor()}>新增规则提供者</Button>
        {providers.length === 0 && <p className="ios-detail">暂无规则提供者</p>}
        <ul className="m-0 list-none space-y-1 p-0">
          {providers.map((entry) => <li key={entry.name} className="ios-card flex items-center justify-between gap-2 px-2">
            <Button variant="plain" className="min-w-0 flex-1 justify-start text-start wrap-anywhere"
              disabled={disabled} onClick={() => openEditor(entry)}>{entry.name}</Button>
            <span className="ios-detail">{sourceLabels[entry.source.kind]}</span>
          </li>)}
        </ul>
      </>}
      {editing && draft && <>
        <Button variant="plain" disabled={disabled} onClick={() => { setEditing(undefined); setError(undefined); }}>返回提供者列表</Button>
        {draft.source.kind === 'unsupported'
          ? <p className="ios-detail">此提供者的高级设置可在 YAML 中编辑。</p>
          : <>
            <label className="block space-y-1">
              <span className="ios-detail">规则提供者名称</span>
              <input className="ios-field" disabled={disabled} value={draft.name}
                onChange={({ target }) => update({ ...draft, name: target.value })} />
            </label>
            <ProviderFields source={draft.source} disabled={disabled} onChange={(source) => update({ ...draft, source })} />
            {draft.source.kind === 'file' && <div className="space-y-2">
              <p className="ios-detail">{unchanged
                ? '支持 IP 网段文本与 age 加密文件。'
                : '请先保存提供者，再打开此项选择 IP 网段文本或 age 加密文件。'}</p>
              {unchanged && approved === draft.name && <p className="ios-detail">规则文件已授权</p>}
              {unchanged && canGrant && <Button variant="outline" disabled={disabled} onClick={() => void attach(draft.name)}>
                {busy === 'authorizing' ? '正在授权' : '选择并授权规则文件'}
              </Button>}
            </div>}
            <Button disabled={disabled} onClick={() => {
              if (draft.source.kind !== 'unsupported') save({
                kind: 'save', original: editing.original, draft: { name: draft.name, source: draft.source },
              });
            }}>{busy === 'saving' ? '正在保存' : '保存规则提供者'}</Button>
          </>}
        {original && <div className="flex flex-wrap gap-2">
          <Button variant="plain" className="text-error" disabled={disabled} onClick={() => {
            if (confirmDelete) save({ kind: 'remove', name: original.name });
            else setConfirmDelete(true);
          }}>{confirmDelete ? '确认删除规则提供者' : '删除规则提供者'}</Button>
          {confirmDelete && <Button variant="plain" disabled={disabled} onClick={() => setConfirmDelete(false)}>取消删除</Button>}
        </div>}
      </>}
      {!providers && !error && <p className="ios-detail" role="status">正在读取规则提供者</p>}
      {error && <p className="text-error wrap-anywhere" role="alert">{error}</p>}
    </div>
  );
}
