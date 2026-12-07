import { ArrowDownUp, Ellipsis, Plus } from 'lucide-react';
import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Link, useSearchParams } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import type {
  ActiveConfig, ProfileAction, ProfileDetail, ProfileId, ProfileList, ProfileSubscriptionSchedule, ProfileSubscriptionUsage,
  ProfileSummary, ReadRequest, SessionId,
} from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { StatusDot } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';
import { useContextPress } from '../components/ui/use-context-press';
import { PageTitle } from '../shell/AppShell';
import { byteLabel } from '../shell/byte-label';
import { connectionConfigIssue, errorMessage, profileScriptError, profileSourceError } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';
import { DocumentBadge } from '../components/ui';
import { ProfileExportSheet } from './ProfileExportSheet';
import { ProfileListSheet, type ProfileListEdit } from './ProfileListSheet';
import { ProfileStructuredSheet, profileSectionOrder, profileSections, type ProfileSection } from './ProfileStructuredSheet';
import { ProfilePreviewSheet } from './ProfilePreviewSheet';
import { SubscriptionScheduleSheet } from './SubscriptionScheduleSheet';
import { SubscriptionQrSheet } from './SubscriptionQrSheet';
import { SubscriptionRepairSheet } from './SubscriptionRepairSheet';
import { authorizeRuleProvider } from './authorize-rule-provider';
import { currentProfileId, profileListRequest, skippedProfileIssues } from './profile-activation';
import { wellFormedProfileText } from './profile-edit';
import { useProfileDocument } from './use-profile-document';

type Feedback = { message: string; error?: boolean };
type ScriptOperation = 'file' | 'save' | 'saved';
type ResourceFocus = 'ruleProvider' | 'script';

const expiryDate = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' });

function SubscriptionUsage({ usage }: { usage: ProfileSubscriptionUsage }) {
  const { quota, expiresAt } = usage;
  const total = quota ? BigInt(quota.total) : 0n;
  const consumed = quota ? BigInt(quota.used) : 0n;
  const fraction = total > 0n ? Math.min(100, Number(consumed * 100n / total)) : 0;
  const quotaLabel = quota && `${byteLabel(quota.used)} / ${byteLabel(quota.total)}`;
  const expires = new Date(Number(expiresAt) * 1000);
  const hasExpiry = expires.getTime() > 0;
  return (
    <dl className="mt-3 space-y-2">
      {quotaLabel && total > 0n && <div>
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <dt className="ios-detail">流量</dt>
          <dd className="ios-detail tabular-nums">{quotaLabel}</dd>
        </div>
        <div className="quota-track" role="meter" aria-label="流量用量"
          aria-valuemin={0} aria-valuemax={100} aria-valuenow={fraction}
          aria-valuetext={quotaLabel}>
          <span style={{ width: `${fraction}%` }} />
        </div>
      </div>}
      {hasExpiry && <div className="flex flex-wrap items-baseline justify-between gap-2">
        <dt className="ios-detail">到期时间</dt>
        <dd className="ios-detail flex flex-wrap items-baseline gap-x-2 tabular-nums">
          <time dateTime={expires.toISOString()}>{expiryDate.format(expires)}</time>
          {expires.getTime() <= Date.now() && <span className="text-error">已到期</span>}
        </dd>
      </div>}
    </dl>
  );
}

function EditForm({
  detail, client, enabled, subscriber, onSaved, initialFocus,
}: {
  detail: ProfileDetail; client: AppClient; enabled: boolean; subscriber: number; onSaved: () => void;
  initialFocus?: ResourceFocus | undefined;
}) {
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const [error, setError] = useState<string>();
  const script = useRef<symbol | null>(null);
  const editGeneration = useRef(0);
  const [scriptPending, setScriptPending] = useState<ScriptOperation>();
  const [scriptStatus, setScriptStatus] = useState<Feedback>();
  const [savedScriptRevision, setSavedScriptRevision] = useState(detail.savedScriptRevision);
  const editor = useProfileDocument({ client, detail, enabled, subscriber });
  const ruleField = useRef<HTMLInputElement>(null);
  const scriptButton = useRef<HTMLButtonElement>(null);
  const hostWindow: Window & { __FLCLASH_VIEWER__?: string } = window;
  const [ruleProviderName, setRuleProviderName] = useState(
    detail.draft.resources.find((resource) => resource.kind === 'ruleProvider')?.provider.name ?? '',
  );
  const canRunScript = detail.draft.format === 'yaml' && detail.draft.resources.length === 0
    && !detail.issues.some((issue) => issue.field === 'ageCredential');

  useEffect(() => {
    if (initialFocus === 'ruleProvider') ruleField.current?.focus();
    if (initialFocus === 'script') scriptButton.current?.focus();
  }, [initialFocus]);

  useLayoutEffect(() => {
    setScriptPending(undefined);
    setScriptStatus(undefined);
    setSavedScriptRevision(detail.savedScriptRevision);
    return () => {
      script.current = null;
      editGeneration.current++;
    };
  }, [client, detail.summary.id, detail.summary.draftRevision, detail.savedScriptRevision, enabled, subscriber]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!enabled || busy.current) return;
    const values = new FormData(event.currentTarget);
    const label = String(values.get('label') ?? '').trim();
    const content = wellFormedProfileText(String(values.get('content') ?? ''));
    if (!label || !content.trim()) {
      setError('请填写名称和配置内容');
      return;
    }
    busy.current = true;
    const submitted = ++editGeneration.current;
    editor.cancelQuery();
    setPending(true);
    setError(undefined);
    try {
      const unchanged = label === detail.draft.label && detail.issues.length === 0 && await editor.sameAsOpen(content);
      if (submitted !== editGeneration.current) return;
      if (unchanged) {
        onSaved();
        return;
      }
      const reply = await client.write({
        requestId: newRequestId(),
        action: {
          kind: 'profiles',
          action: {
            kind: 'saveDraft', id: detail.summary.id, expected: detail.summary.draftRevision,
            draft: { ...detail.draft, label, content },
          },
        },
      });
      if (submitted === editGeneration.current && reply.kind === 'profiles' && reply.reply.kind === 'saveDraft') onSaved();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  async function handleScript(operation: ScriptOperation) {
    const textarea = editor.textarea.current;
    if (!textarea || !enabled || !canRunScript || busy.current || script.current) return;
    const original = textarea.value;
    if (operation !== 'save' && !original.trim()) {
      setScriptStatus({ message: '请填写配置内容', error: true });
      return;
    }
    const ticket = Symbol();
    const generation = editGeneration.current;
    const current = () => script.current === ticket && (operation === 'save'
      || (editGeneration.current === generation && textarea.value === original));
    script.current = ticket;
    setScriptPending(operation);
    setScriptStatus(undefined);
    try {
      const target = { id: detail.summary.id, expected: detail.summary.draftRevision };
      let action: ProfileAction;
      if (operation === 'saved') {
        if (!savedScriptRevision) return;
        action = { kind: 'previewSavedScript', ...target, scriptRevision: savedScriptRevision, content: wellFormedProfileText(original) };
      } else {
        const selected = await client.write({
          requestId: newRequestId(), action: { kind: 'native', action: {
            kind: 'selectScriptFile', ...(operation === 'save' ? { saveFor: target.id } : {}),
          } },
        });
        if (!current() || selected.kind !== 'native' || selected.reply.kind !== 'file' || !selected.reply.grant) return;
        const { grant } = selected.reply;
        action = operation === 'save'
          ? { kind: 'saveScript', ...target, grant, ...(savedScriptRevision ? { scriptRevision: savedScriptRevision } : {}) }
          : { kind: 'previewScript', ...target, grant, content: wellFormedProfileText(original) };
      }
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action },
      });
      if (!current() || result.kind !== 'profiles') return;
      if (result.reply.kind === 'saveScript') {
        setSavedScriptRevision(result.reply.scriptRevision);
        setScriptStatus({ message: 'JavaScript 已保存到此订阅' });
        return;
      }
      if (result.reply.kind !== 'previewScript' && result.reply.kind !== 'previewSavedScript') return;
      textarea.value = result.reply.content;
      editor.changed(textarea.value);
      setScriptStatus({ message: '脚本结果已载入，请检查后保存草稿' });
    } catch (reason) {
      if (current()) setScriptStatus({ message: profileScriptError(reason), error: true });
    } finally {
      if (script.current === ticket) {
        script.current = null;
        setScriptPending(undefined);
      }
    }
  }

  async function attachRuleProvider() {
    const textarea = editor.textarea.current;
    const provider = ruleProviderName.trim();
    if (!enabled || busy.current || script.current || !textarea?.form || !provider) return;
    busy.current = true;
    setPending(true);
    setError(undefined);
    const generation = ++editGeneration.current;
    try {
      const values = new FormData(textarea.form);
      if (String(values.get('label') ?? '').trim() !== detail.draft.label
        || !await editor.sameAsOpen(wellFormedProfileText(textarea.value))) {
        setError('请先保存配置草稿，再授权规则文件。');
        return;
      }
      if (generation !== editGeneration.current) return;
      const target = { id: detail.summary.id, expected: detail.summary.draftRevision, provider };
      if (await authorizeRuleProvider(client, target, () => generation === editGeneration.current)) onSaved();
    } catch (reason) {
      if (generation === editGeneration.current) setError(profileSourceError(reason));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  return (
    <form className="space-y-3" onSubmit={(event) => void submit(event)}>
      <label className="block space-y-1">
        <span className="ios-detail">名称</span>
        <input className="ios-field" name="label" defaultValue={detail.draft.label} required disabled={!enabled || pending} />
      </label>
      <label className={editor.fold ? 'hidden' : 'block space-y-1'}>
        <span className="ios-detail">配置内容</span>
        <textarea
          ref={editor.textarea}
          className="ios-field resize-y font-mono"
          name="content"
          defaultValue={detail.draft.content}
          rows={7}
          disabled={!enabled || pending}
          spellCheck={false}
          autoComplete="off"
          onSelect={editor.checkSelection}
          onChange={(event) => {
            editGeneration.current++;
            setScriptStatus(undefined);
            editor.changed(event.currentTarget.value);
          }}
          required
        />
      </label>
      {editor.fold && (
        <section aria-label="配置内容（折叠预览）" className="space-y-2">
          <p className="ios-detail">配置内容（折叠预览）</p>
          <div className="ios-field max-h-64 overflow-auto font-mono">
            <pre className="m-0">{editor.fold.head}</pre>
            <Button type="button" variant="plain" ref={editor.expandButton}
              onClick={editor.expandBlock}>
              展开第 {editor.fold.startLine + 1}–{editor.fold.endLine + 1} 行
            </Button>
            {editor.fold.tail && <pre className="m-0">{editor.fold.tail}</pre>}
          </div>
        </section>
      )}
      {detail.issues.length > 0 && <p className="ios-detail text-error">{errorMessage(detail.issues[0])}</p>}
      {error && <p className="text-error" role="alert">{error}</p>}
      {editor.feedback && <p className={editor.feedback.kind === 'error' ? 'text-error' : 'ios-detail'}
        role={editor.feedback.kind === 'error' ? 'alert' : 'status'}>{editor.feedback.message}</p>}
      {scriptStatus && <p className={scriptStatus.error ? 'text-error' : 'ios-detail'}
        role={scriptStatus.error ? 'alert' : 'status'}>{scriptStatus.message}</p>}
      {!editor.fold && detail.draft.format === 'yaml' && hostWindow.__FLCLASH_VIEWER__ && <div className="space-y-2">
        <label className="block space-y-1">
          <span className="ios-detail">本地规则 Provider 名称</span>
          <input ref={ruleField} className="ios-field" value={ruleProviderName} maxLength={128} disabled={!enabled || pending}
            onChange={(event) => setRuleProviderName(event.target.value)} />
        </label>
        <p className="ios-detail">授权一个已保存的 file / text / ipcidr 规则 Provider。规则文本上限 1 MiB。选择 age 加密文件时还需选择身份文件。授权后在订阅页应用配置。</p>
        <Button type="button" variant="outline" disabled={!enabled || pending || !!scriptPending || !ruleProviderName.trim()}
          onClick={() => void attachRuleProvider()}>选择并授权规则文件</Button>
      </div>}
      <div className="flex flex-wrap justify-between gap-2">
        {!editor.fold && <>
          <Button type="button" variant="outline" disabled={!enabled || pending || !editor.ready}
            onClick={() => void editor.queryIndex('matchingBracket')}>跳转到匹配括号</Button>
          {detail.draft.format === 'yaml' && <>
            <Button type="button" variant="outline" disabled={!enabled || pending || !editor.ready}
              aria-expanded={editor.index?.kind === 'words'} onClick={() => void editor.queryIndex('wordCompletions')}>词语补全</Button>
            <Button type="button" variant="outline" disabled={!enabled || pending || !editor.ready}
              aria-expanded={editor.index?.kind === 'blocks'} onClick={() => void editor.queryIndex('folds')}>结构导航</Button>
          </>}
          {canRunScript && <>
            <Button type="button" variant="outline" disabled={!enabled || pending || !!scriptPending}
              onClick={() => void handleScript('file')}>{scriptPending === 'file' ? '正在运行脚本' : '运行 JavaScript'}</Button>
            <Button ref={scriptButton} type="button" variant="outline" disabled={!enabled || pending || !!scriptPending}
              onClick={() => void handleScript('save')}>{scriptPending === 'save' ? '正在保存脚本' : savedScriptRevision ? '替换已保存脚本' : '选择并保存脚本'}</Button>
            {savedScriptRevision && <Button type="button" variant="outline" disabled={!enabled || pending || !!scriptPending}
              onClick={() => void handleScript('saved')}>{scriptPending === 'saved' ? '正在运行脚本' : '运行已保存脚本'}</Button>}
          </>}
        </>}
        <Button type="submit" disabled={!enabled || pending}>{pending ? '正在保存' : '保存'}</Button>
      </div>
      {editor.index?.kind === 'words' && (
        <ul aria-label="可补全的词" className="flex list-none flex-wrap gap-2 p-0">
          {editor.index.options.map((word) => <li key={word}>
            <Button type="button" variant="plain" disabled={!enabled || pending} onClick={() => {
              if (editor.insertWord(word)) {
                editGeneration.current++;
                setScriptStatus(undefined);
              }
            }}>{word}</Button>
          </li>)}
        </ul>
      )}
      {editor.index?.kind === 'blocks' && (
        <ul aria-label="结构区块" className="flex list-none flex-wrap gap-2 p-0">
          {editor.index.options.map((block) => {
            const { startLine, endLine, offset, indentLevel } = block;
            return <li key={startLine} className="flex flex-wrap items-center">
              <Button type="button" variant="plain" disabled={!enabled || pending}
                onClick={() => editor.jumpToBlock(offset)}>
                第 {startLine + 1}–{endLine + 1} 行{indentLevel > 0 && ` · 缩进 ${indentLevel} 层`}
              </Button>
              <Button type="button" variant="plain" disabled={!enabled || pending || !!scriptPending}
                onClick={() => editor.foldBlock(block)}>折叠第 {startLine + 1}–{endLine + 1} 行</Button>
            </li>;
          })}
        </ul>
      )}
    </form>
  );
}

export function ProfileEditSheet({
  profile, client, session, enabled, subscriber, onSaved, onClose, initialFocus,
}: {
  profile: ProfileSummary; client: AppClient; session: SessionId;
  enabled: boolean; subscriber: number; onSaved: () => void; onClose: () => void;
  initialFocus?: ResourceFocus;
}) {
  const request = useMemo(() => ({
    kind: 'profiles', query: { kind: 'detail', id: profile.id },
  }) satisfies ReadRequest, [profile.id]);
  const [refresh, setRefresh] = useState(0);
  const read = useAppRead(client, request, `${session}:${profile.id}`, { enabled, refresh });
  const detail = read.kind === 'success' && read.reply.kind === 'profiles' && read.reply.reply.kind === 'detail'
    ? read.reply.reply.detail : null;

  return (
    <IosSheet title="编辑订阅" onClose={onClose}>
      {detail ? (
        <EditForm key={detail.summary.draftRevision} client={client} detail={detail} enabled={enabled}
          subscriber={subscriber} onSaved={onSaved} initialFocus={initialFocus} />
      ) : read.kind === 'error' ? (
        <div className="space-y-2">
          <p className="text-error" role="alert">暂无法读取订阅配置</p>
          <Button variant="outline" disabled={!enabled} onClick={() => setRefresh((value) => value + 1)}>重新读取</Button>
        </div>
      ) : <p className="text-muted" role="status">{enabled ? '正在读取配置' : '宿主暂不可用'}</p>}
    </IosSheet>
  );
}

export const ProfilesPage = memo(function ProfilesPage({
  client, session, enabled, config, subscriber, canCopyLink, canShareQr,
}: { client: AppClient; session: SessionId | null; enabled: boolean; config: ActiveConfig | undefined; subscriber: number;
  canCopyLink: boolean; canShareQr: boolean }) {
  const [params] = useSearchParams();
  const from = params.get('from');
  const resourceProfile = params.get('profile');
  const resourcesBack = resourceProfile
    ? `/settings/resources?profile=${encodeURIComponent(resourceProfile)}` : '/settings/resources';
  const [reload, setReload] = useState(0);
  const [activationPending, setActivationPending] = useState(false);
  const activationInFlight = useRef(false);
  const [editing, setEditing] = useState<ProfileSummary>();
  const [menu, setMenu] = useState<ProfileSummary>();
  const [listAction, setListAction] = useState<{ session: SessionId; edit: ProfileListEdit }>();
  const [savedList, setSavedList] = useState<{ session: SessionId; before: ProfileList; list: ProfileList }>();
  const [previewing, setPreviewing] = useState<ProfileSummary>();
  const [exporting, setExporting] = useState<ProfileSummary>();
  const [sharingQr, setSharingQr] = useState<ProfileSummary>();
  const [repairing, setRepairing] = useState<ProfileSummary>();
  const [structuredEditor, setStructuredEditor] = useState<{ profile: ProfileSummary; section: ProfileSection }>();
  const [scheduleEdit, setScheduleEdit] = useState<{ label: string; schedule: ProfileSubscriptionSchedule }>();
  const [pending, setPending] = useState<ReadonlySet<ProfileId>>(new Set());
  const inFlight = useRef(new Set<ProfileId>());
  const [feedback, setFeedback] = useState<ReadonlyMap<ProfileId, Feedback>>(new Map());
  const bindContext = useContextPress(setMenu);
  const read = useAppRead(client, profileListRequest, session, { enabled, refresh: reload });
  const loadedList = read.kind === 'success' && read.reply.kind === 'profiles' && read.reply.reply.kind === 'list'
    ? read.reply.reply.list : null;
  const list = savedList?.session === session && savedList.before === loadedList ? savedList.list : loadedList;
  const remoteIds = useMemo(() => new Set(list?.subscriptionSchedules?.map(({ id }) => id)), [list]);
  const primaryId = list?.enabledIds[0];
  const savedRevision = config?.savedRevision;
  const appliedRevision = config?.runningRevision ?? config?.latestApply?.savedRevision;
  const canApply = !!savedRevision && savedRevision !== appliedRevision;
  const subscriptionUsage = useMemo(() => new Map(list?.subscriptionUsage?.map((entry) => [entry.id, entry])), [list]);
  const menuSchedule = menu && list?.subscriptionSchedules?.find((schedule) => schedule.id === menu.id);
  const currentId = currentProfileId(config);
  const latestApply = config?.latestApply;
  const skippedIssues = useMemo(() => skippedProfileIssues(latestApply), [latestApply]);
  const listEdit = listAction?.session === session ? listAction.edit : undefined;
  const deleteId = listEdit?.kind === 'delete' ? listEdit.profile.id : null;
  const deletingActive = !!deleteId && !!config?.runningRevision
    && (config.primaryProfile === deleteId || config.activeSourceIds.includes(deleteId));
  const deletingApplied = !!deleteId && !!config?.latestApply
    && (config.primaryProfile === deleteId || config.latestApply.activeSourceIds.includes(deleteId));

  function refreshList() {
    setReload((value) => value + 1);
  }

  function finishListEdit(updated: ProfileList) {
    if (session && loadedList) setSavedList({ session, before: loadedList, list: updated });
    setListAction((action) => action === listAction ? undefined : action);
    refreshList();
  }

  function openListEdit(edit: ProfileListEdit) {
    if (session) setListAction({ session, edit });
  }

  async function changeActivation(profile: ProfileSummary, action: 'enable' | 'disable' | 'primary' | 'apply') {
    if (!enabled || !session || !loadedList || !list || activationInFlight.current) return;
    activationInFlight.current = true;
    setActivationPending(true);
    const { id } = profile;
    try {
      let notice: Feedback;
      if (action === 'apply') {
        if (!savedRevision || !canApply || id !== primaryId) return;
        const result = await client.write({
          requestId: newRequestId(), action: { kind: 'profiles', action: {
            kind: 'apply', revision: savedRevision, expected: config?.runningRevision ?? savedRevision,
          } },
        });
        if (result.kind !== 'profiles' || result.reply.kind !== 'apply') return;
        const { receipt } = result.reply;
        if (receipt.issues.length && receipt.savedRevision !== receipt.runningRevision) {
          notice = { message: errorMessage(receipt.issues[0]), error: true };
        } else if (receipt.issues.length) {
          notice = { message: skippedProfileIssues(receipt).size ? '部分订阅未生效' : '配置已应用，有警告' };
        } else {
          notice = { message: receipt.runningRevision === savedRevision ? '配置已应用' : '配置将在下次连接时使用' };
        }
      } else {
        const otherIds = list.enabledIds.filter((item) => item !== id);
        const ids = action === 'primary' ? [id, ...otherIds] : action === 'enable' ? [...otherIds, id] : otherIds;
        const result = await client.write({
          requestId: newRequestId(), action: { kind: 'profiles', action: { kind: 'setEnabled', ids } },
        });
        if (result.kind !== 'profiles' || result.reply.kind !== 'setEnabled') return;
        setSavedList({ session, before: loadedList, list: result.reply.list });
        notice = { message: action === 'primary' ? '已设为主配置' : action === 'enable' ? '已启用' : '已停用' };
      }
      setFeedback((current) => new Map([...current, [id, notice]]));
      refreshList();
    } catch (reason) {
      setFeedback((current) => new Map([...current, [id, { message: errorMessage(reason), error: true }]]));
    } finally {
      activationInFlight.current = false;
      setActivationPending(false);
    }
  }

  async function refreshProfile(profile: ProfileSummary) {
    const { id, draftRevision } = profile;
    if (!enabled || inFlight.current.has(id)) return;
    inFlight.current.add(id);
    setPending(new Set(inFlight.current));
    setFeedback((current) => new Map([...current, [id, { message: '正在更新' }]]));
    try {
      const result = await client.write({
        requestId: newRequestId(), action: { kind: 'profiles', action: { kind: 'refresh', ids: [id] } },
      });
      if (result.kind === 'profiles' && result.reply.kind === 'refresh') {
        const [issue] = result.reply.issues;
        const updated = result.reply.profiles.some((item) => item.id === id && item.draftRevision !== draftRevision);
        const notice = issue ? { message: profileSourceError(issue), error: true }
          : { message: updated ? '已更新' : '更新请求已处理' };
        setFeedback((current) => new Map([...current, [id, notice]]));
        refreshList();
      }
    } catch (reason) {
      setFeedback((current) => new Map([...current, [id, { message: errorMessage(reason), error: true }]]));
    } finally {
      inFlight.current.delete(id);
      setPending(new Set(inFlight.current));
    }
  }

  function edit(profile: ProfileSummary) {
    setMenu(undefined);
    setEditing(profile);
  }

  async function copyLink(profile: ProfileSummary) {
    const { id } = profile;
    if (!enabled || !canCopyLink || inFlight.current.has(id)) return;
    inFlight.current.add(id);
    setPending(new Set(inFlight.current));
    setMenu(undefined);
    try {
      const reply = await client.write({
        requestId: newRequestId(), action: { kind: 'native', action: { kind: 'copySubscriptionLink', id } },
      });
      if (reply.kind === 'native' && reply.reply.kind === 'subscriptionLinkCopied') {
        setFeedback((current) => new Map([...current, [id, { message: '订阅链接已复制' }]]));
      }
    } catch (reason) {
      setFeedback((current) => new Map([...current, [id, { message: errorMessage(reason), error: true }]]));
    } finally {
      inFlight.current.delete(id);
      setPending(new Set(inFlight.current));
    }
  }

  return (
    <>
      <PageTitle back={from === 'home' ? { to: '/home', label: '仪表盘' }
        : from === 'rules' ? { to: '/settings/rules', label: '应用与分流' }
          : from === 'resources' ? { to: resourcesBack, label: '资源' }
            : from === 'restore' ? { to: '/settings/legacy-restore', label: '旧版迁移' } : undefined}
        actions={<>
          {list && <Button variant="icon" aria-label="订阅排序" aria-haspopup="dialog"
            disabled={!enabled || activationPending || list.profiles.length < 2}
            onClick={() => openListEdit({ kind: 'sort', profiles: list.profiles })}>
            <ArrowDownUp className="size-5" aria-hidden="true" />
          </Button>}
          <Button asChild variant="plain"><Link to="/profiles/import">
            <Plus className="size-5 shrink-0" aria-hidden="true" />添加订阅
          </Link></Button>
        </>}>配置</PageTitle>
      <div className="ios-stack profile-index">
        {list?.profiles.length ? (
          <>
            {list.profiles.map((profile) => {
              const status = feedback.get(profile.id);
              const issue = skippedIssues.get(profile.id);
              const usage = subscriptionUsage.get(profile.id);
              const current = profile.id === currentId;
              const busy = pending.has(profile.id);
              const primary = primaryId === profile.id;
              const checked = list.enabledIds.includes(profile.id);
              return (
                <article className="ios-card ios-context-target px-4 pt-2 pb-3" key={profile.id} {...bindContext(profile)}>
                  <div className="flex min-w-0 items-center gap-2">
                    <DocumentBadge format={profile.format === 'yaml' ? 'YAML' : 'LIST'} />
                    <h3 className="min-w-0 flex-1 font-semibold wrap-anywhere">{profile.label}</h3>
                    <Button
                      variant="icon" aria-haspopup="dialog" aria-label={`更多操作，${profile.label}`}
                      onClick={() => setMenu(profile)}
                    ><Ellipsis className="size-5" aria-hidden="true" /></Button>
                  </div>
                  <div className="mt-2 flex min-h-8 min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                    {current && <span className="ios-badge text-accent"><StatusDot tone={enabled ? 'success' : 'neutral'} />当前使用</span>}
                    {primary && !current && <span className="ios-badge text-accent">主配置</span>}
                    <span className="ios-detail">{remoteIds.has(profile.id) ? '订阅' : '本地配置'}
                      {profile.format === 'proxyList' && ' · 节点列表'}</span>
                    <Switch className="ml-auto" aria-label={`启用${profile.label}`} checked={checked}
                      disabled={!enabled || activationPending || busy}
                      onCheckedChange={(value) => void changeActivation(profile, value ? 'enable' : 'disable')} />
                  </div>
                  {usage && <SubscriptionUsage usage={usage} />}
                  {issue && <p className="mt-2 text-error">{connectionConfigIssue(issue)?.detail ?? profileSourceError(issue)}</p>}
                  {status && <p className={status.error ? 'mt-2 text-error' : 'ios-detail mt-2'} role={status.error ? 'alert' : 'status'}>
                    {status.message}
                  </p>}
                  {primary && canApply && <Button variant="outline" className="mt-2"
                    disabled={!enabled || activationPending || busy}
                    onClick={() => void changeActivation(profile, 'apply')}>应用配置</Button>}
                </article>
              );
            })}
            {latestApply && <section className="workspace-wide" aria-label="应用回执">
              <h2 className="ios-section-title">应用回执</h2>
              <dl className="ios-card px-4">
                <div className="flex justify-between gap-3 py-3"><dt>生效来源</dt><dd>{config?.activeSourceIds.length ?? 0} 份</dd></div>
                <div className="flex justify-between gap-3 border-t border-divider py-3"><dt>最近应用</dt>
                  <dd>{skippedIssues.size ? '部分来源跳过' : latestApply.issues.length ? '有应用问题'
                    : latestApply.runningRevision === latestApply.savedRevision ? '已应用' : '未生效'}</dd></div>
                {config?.savedRevision && config.savedRevision !== latestApply.savedRevision &&
                  <div className="flex justify-between gap-3 border-t border-divider py-3">
                    <dt>最新修改</dt><dd>已保存，待应用</dd>
                  </div>}
              </dl>
            </section>}
          </>
        ) : (
          <Card className="workspace-wide space-y-2 p-4">
            <p className={read.kind === 'error' ? 'text-error' : 'text-muted'} role={read.kind === 'error' ? 'alert' : 'status'}>
              {list ? '暂无订阅' : read.kind === 'loading' ? '正在读取订阅' : '暂无法读取订阅'}
            </p>
            {read.kind === 'error' && <Button variant="outline" onClick={refreshList} disabled={!enabled}>重新读取</Button>}
          </Card>
        )}
      </div>
      {menu && (
        <IosSheet title={menu.label} onClose={() => setMenu(undefined)}>
          <div className="ios-card ios-list">
            {menu.id !== primaryId && <button className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || activationPending || pending.has(menu.id)}
              onClick={() => { void changeActivation(menu, 'primary'); setMenu(undefined); }}
            >设为主配置</button>}
            <button
              className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || pending.has(menu.id)}
              onClick={() => { void refreshProfile(menu); setMenu(undefined); }}
            >更新</button>
            <button
              className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || pending.has(menu.id)}
              onClick={() => edit(menu)}
            >编辑</button>
            {menu.format === 'yaml' && profileSectionOrder.map((section) =>
              <button key={section} className="ios-tile ios-interactive text-accent" type="button" disabled={!enabled || pending.has(menu.id)}
                onClick={() => { setStructuredEditor({ profile: menu, section }); setMenu(undefined); }}
              >{profileSections[section]}</button>)}
            <button className="ios-tile ios-interactive text-accent" type="button" disabled={!enabled}
              onClick={() => { setPreviewing(menu); setMenu(undefined); }}
            >运行配置预览</button>
            {menuSchedule && <button className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled}
              onClick={() => { setScheduleEdit({ label: menu.label, schedule: menuSchedule }); setMenu(undefined); }}
            >自动更新设置</button>}
            {menuSchedule && <button className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || pending.has(menu.id)}
              onClick={() => { setRepairing(menu); setMenu(undefined); }}>更新订阅链接或私钥</button>}
            {canCopyLink && menuSchedule && <button className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || pending.has(menu.id)} onClick={() => void copyLink(menu)}>复制订阅链接</button>}
            {canShareQr && menuSchedule && <button className="ios-tile ios-interactive text-accent" type="button"
              disabled={!enabled || pending.has(menu.id)} onClick={() => { setSharingQr(menu); setMenu(undefined); }}>查看二维码</button>}
            <button className="ios-tile ios-interactive text-accent" type="button" disabled={!enabled || pending.has(menu.id)}
              onClick={() => { setExporting(menu); setMenu(undefined); }}>导出配置</button>
            <Link className="ios-tile ios-interactive text-accent"
              to={`/settings/resources?profile=${encodeURIComponent(menu.id)}`}>资源</Link>
            <button className="ios-tile ios-interactive text-error" type="button" disabled={!enabled || pending.has(menu.id)}
              onClick={() => { openListEdit({ kind: 'delete', profile: menu }); setMenu(undefined); }}>
              删除订阅
            </button>
          </div>
        </IosSheet>
      )}
      {previewing && session && <ProfilePreviewSheet client={client} enabled={enabled}
        profile={previewing} session={session} onClose={() => { setPreviewing(undefined); refreshList(); }} />}
      {sharingQr && <SubscriptionQrSheet client={client} enabled={enabled} profile={sharingQr} onClose={() => setSharingQr(undefined)} />}
      {repairing && <SubscriptionRepairSheet client={client} enabled={enabled} profile={repairing}
        onClose={() => { setRepairing(undefined); refreshList(); }} onSaved={() => {
          setFeedback((current) => new Map([...current, [repairing.id, { message: '订阅已更新' }]]));
          setRepairing(undefined);
          refreshList();
        }} />}
      {exporting && <ProfileExportSheet client={client} enabled={enabled} profile={exporting}
        onClose={() => { setExporting(undefined); refreshList(); }} onSaved={() => {
          setFeedback((current) => new Map([...current, [exporting.id, { message: '配置已导出' }]]));
          setExporting(undefined);
        }} />}
      {structuredEditor && session && <ProfileStructuredSheet client={client} enabled={enabled} {...structuredEditor} session={session}
        onClose={() => setStructuredEditor(undefined)} onSaved={() => { refreshList(); setStructuredEditor(undefined); }} />}
      {scheduleEdit && <SubscriptionScheduleSheet client={client} enabled={enabled} {...scheduleEdit}
        onClose={() => setScheduleEdit(undefined)} onReload={refreshList}
        onSaved={() => { refreshList(); setScheduleEdit(undefined); }} />}
      {editing && session && (
        <ProfileEditSheet
          profile={editing} client={client} session={session} enabled={enabled} subscriber={subscriber}
          onSaved={() => { refreshList(); setEditing(undefined); }}
          onClose={() => setEditing(undefined)}
        />
      )}
      {listEdit && <ProfileListSheet key={session} edit={listEdit} client={client} enabled={enabled}
        active={deletingActive} applied={deletingApplied} onSaved={finishListEdit}
        onClose={() => setListAction(undefined)} onReload={() => { setListAction(undefined); refreshList(); }} />}
    </>
  );
});
