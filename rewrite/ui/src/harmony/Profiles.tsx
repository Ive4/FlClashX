import { ArrowDown, ArrowDownUp, ArrowUp, Check, CirclePlus, CloudDownload, Ellipsis, Eye, EyeOff, FileCode, FileText, FileUp, FolderOpen, Layers3, Link2, ListPlus, QrCode, ScanLine, Server } from 'lucide-react';
import { useId, useState } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { Card } from './components/card';
import { IosGroupLink, IosGroupTile, IosGroupedSection, StatusDot } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { Switch } from './components/switch';
import { useContextPress } from './components/use-context-press';
import { PageTitle } from './AppShell';
import { isDesktop, sampleYaml, type Profile, type ProfileKind, type UiPlatform } from './sample-data';
import { ActionMenu, ActionRow, ConfirmSheet, EditorFields, FormSheet, IconAction, PopupMenu, Segments, choice, field, homeBack, textValue, toggle, type FieldGroup, type FieldValues } from './view';

type ProfilePanel = { kind: 'menu' | 'delete' | 'preview' | 'running' | 'qr' | 'export'; profile: Profile } | { kind: 'sort' };
export const profilesBack = { to: '/profiles', label: '配置' };

type ProfilesProps = {
  profiles: Profile[];
  draft: string[];
  applied: string[];
  showApplyError: boolean;
  setDraft: (ids: string[]) => void;
  onApply: () => void;
  onRemove: (profile: Profile) => void;
  onSort: (profiles: Profile[]) => void;
  add: (draft: ImportDraft) => void;
};

function ProfileSort({ profiles, close, save }: {
  profiles: Profile[]; close: () => void; save: (profiles: Profile[]) => void;
}) {
  const [ordered, setOrdered] = useState(profiles);
  function move(index: number, by: number) {
    const item = ordered[index];
    const neighbor = ordered[index + by];
    if (!item || !neighbor) return;
    const next = [...ordered];
    next[index] = neighbor;
    next[index + by] = item;
    setOrdered(next);
  }

  return (
    <IosSheet title="配置排序" onClose={close}>
      <IosGroupedSection>
        {ordered.map((profile, index) => (
          <div className="ios-tile" key={profile.id}>
            <span className="ios-tile-label">{profile.name}</span>
            <IconAction icon={ArrowUp} label={`上移${profile.name}`} disabled={index === 0} onClick={() => move(index, -1)} />
            <IconAction icon={ArrowDown} label={`下移${profile.name}`} disabled={index === ordered.length - 1} onClick={() => move(index, 1)} />
          </div>
        ))}
      </IosGroupedSection>
      <div className="ui-form-actions">
        <Button type="button" variant="plain" onClick={close}>取消</Button>
        <Button type="button" onClick={() => save(ordered)}>保存</Button>
      </div>
    </IosSheet>
  );
}

export function Profiles({ profiles, draft, applied, showApplyError, setDraft, onApply, onRemove, onSort, platform, add }: ProfilesProps & { platform: UiPlatform }) {
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [panel, setPanel] = useState<ProfilePanel | null>(null);
  const [addAnchor, setAddAnchor] = useState<DOMRect | null>(null);
  const [importKind, setImportKind] = useState<ImportKind | null>(null);
  const [notice, setNotice] = useState<string>();
  const [failed, setFailed] = useState(false);
  const [hasShownError, setHasShownError] = useState(false);
  const openMenu = (profile: Profile) => setPanel({ kind: 'menu', profile });
  const press = useContextPress(openMenu);
  const fromHome = params.get('from') === 'home';
  const back = fromHome ? homeBack : undefined;
  const from = fromHome ? '?from=home' : '';
  const pending = draft.length !== applied.length || draft.some((id, index) => id !== applied[index]);
  const close = () => setPanel(null);

  function changeDraft(ids: string[]) {
    setDraft(ids);
    setNotice(undefined);
    setFailed(false);
  }

  function apply() {
    if (showApplyError && !hasShownError) {
      setFailed(true);
      setHasShownError(true);
      return;
    }
    onApply();
    setFailed(false);
    setNotice('配置已生效 · 示例');
  }

  function menu(profile: Profile) {
    const url = profile.kind === '订阅';
    return [
      { label: '预览配置', action: () => setPanel({ kind: 'preview', profile }) },
      { label: '查看运行配置', action: () => setPanel({ kind: 'running', profile }) },
      { label: url ? '编辑订阅' : '编辑配置', action: () => navigate(`/profiles/${profile.id}${from}`) },
      { label: profile.kind === '自定义配置' ? '自定义配置' : '扩展配置', action: () => navigate(`/profiles/${profile.id}/extend${from}`) },
      ...(url ? [
        { label: '更新订阅', action: () => { setNotice(`${profile.name} · 更新完成示例`); close(); } },
        { label: '复制订阅链接', action: () => { setNotice('复制链接后的反馈示例'); close(); } },
        { label: '查看二维码', action: () => setPanel({ kind: 'qr', profile }) },
      ] : []),
      { label: '导出配置', action: () => setPanel({ kind: 'export', profile }) },
      ...(draft[0] === profile.id ? [] : [{ label: '设为主配置', action: () => {
        changeDraft([profile.id, ...draft.filter((id) => id !== profile.id)]);
        close();
      } }]),
      { label: '删除配置', danger: true, action: () => setPanel({ kind: 'delete', profile }) },
    ];
  }

  return (
    <>
      <PageTitle back={back} actions={profiles.length > 0 && <>
        <IconAction icon={CloudDownload} label="更新全部" disabled={!profiles.some(({ kind }) => kind === '订阅')}
          onClick={() => setNotice('订阅更新完成 · 示例')} />
        <IconAction icon={ArrowDownUp} label="配置排序" disabled={profiles.length < 2} onClick={() => setPanel({ kind: 'sort' })} />
        <Button variant="icon" type="button" aria-label="添加配置" aria-haspopup="menu"
          onClick={(event) => setAddAnchor(event.currentTarget.getBoundingClientRect())}>
          <CirclePlus className="size-5" aria-hidden="true" />
        </Button>
      </>}>配置</PageTitle>
      <div className="ios-stack">
        {pending && (
          <Card className="ui-inset-card">
            <div className="ui-split-head">
              <span className="flex min-w-0 items-center gap-2"><StatusDot tone="warning" /><strong>待应用</strong></span>
              <Button type="button" variant="outline" onClick={apply}>{failed ? '重试' : '应用配置'}</Button>
            </div>
            <p className="ios-detail">首页显示上一次生效的配置。</p>
            {failed && <p role="alert" className="text-error">示例应用失败。上一次生效的配置仍可查看。</p>}
          </Card>
        )}
        {notice && <p className="ios-detail" role="status">{notice}</p>}
        {profiles.length ? profiles.map((profile) => {
          const { id, name, kind, used, expires } = profile;
          const enabled = draft.includes(id);
          const active = applied.includes(id);
          return (
            <article className="ios-card ui-profile-card ios-context-target" key={id}
              data-enabled={enabled || undefined} aria-labelledby={`profile-${id}`} {...press(profile)}>
              <div className="ui-profile-card-head">
                <div className="min-w-0">
                  <h2 id={`profile-${id}`} className="ui-profile-name">
                    {name}{expires && <span className="ios-badge">{expires}到期</span>}
                  </h2>
                  <div className="ui-profile-status">
                    <span className="ios-detail">{kind}</span>
                    {draft[0] === id && <span className="ios-detail text-accent font-semibold">主配置</span>}
                    {active && <span className="ui-inline-status"><StatusDot tone="success" />已生效</span>}
                    {enabled !== active && <span className="ios-detail text-warning">待应用</span>}
                  </div>
                </div>
                <Switch aria-label={`启用${name}`} checked={enabled}
                  onCheckedChange={(checked) => changeDraft(checked ? [...draft, id] : draft.filter((entry) => entry !== id))} />
                <IconAction icon={Ellipsis} label={`更多操作，${name}`} onClick={() => openMenu(profile)} />
              </div>
              {used && (
                <div className="ui-profile-quota">
                  <span className="ios-detail tabular-nums">{used}</span>
                  <span className="ios-detail">上次更新 14:20</span>
                </div>
              )}
            </article>
          );
        }) : <section className="ui-profile-empty">
          <span className="ui-empty-profile-art" aria-hidden="true"><FileText /></span>
          <h2>暂无配置</h2>
          <p>添加一个配置文件后即可开始使用</p>
          <Button type="button" variant="plain" aria-haspopup="menu"
            onClick={(event) => setAddAnchor(event.currentTarget.getBoundingClientRect())}>
            <CirclePlus className="size-5" aria-hidden="true" />添加配置
          </Button>
        </section>}
      </div>
      {addAnchor && <PopupMenu title="添加配置" anchor={addAnchor} close={() => setAddAnchor(null)}
        options={profileImportChoices(platform).map(({ kind, label, icon, section }) => ({
          label, icon, section,
          action: () => {
            setAddAnchor(null);
            setImportKind(kind);
          },
        }))} />}
      {importKind && <ImportSheet kind={importKind} close={() => setImportKind(null)} change={setImportKind}
        add={(item) => { add(item); setImportKind(null); }} />}
      {panel?.kind === 'menu' && <ActionMenu title={panel.profile.name} options={menu(panel.profile)} close={close} />}
      {panel?.kind === 'preview' && <ConfigPreview title="预览配置" name={panel.profile.name} close={close} />}
      {panel?.kind === 'running' && (
        <ConfigPreview title="运行配置" name={panel.profile.name} close={close}
          empty={!applied.includes(panel.profile.id)} />
      )}
      {panel?.kind === 'delete' && <ConfirmSheet title="删除配置" action="确认删除" danger close={close}
        confirm={() => { onRemove(panel.profile); close(); }}>删除「{panel.profile.name}」？</ConfirmSheet>}
      {panel?.kind === 'sort' && <ProfileSort profiles={profiles} close={close} save={(items) => { onSort(items); close(); }} />}
      {panel?.kind === 'qr' && <IosSheet title="订阅二维码" onClose={close}>
        <div className="ui-qr-area"><QrCode className="size-20 text-accent" aria-hidden="true" /><p className="ios-detail">二维码显示区域</p></div>
        <p className="ios-detail wrap-anywhere">{panel.profile.address}</p>
      </IosSheet>}
      {panel?.kind === 'export' && <FormSheet title="导出配置" close={close}
        groups={[{ title: '文件', fields: [field('name', '文件名', `${panel.profile.name}.yaml`)] }]}
        action="导出" save={() => { setNotice('导出完成 · 示例'); close(); }} />}
    </>
  );
}

export function ConfigPreview({ title, name, close, empty = false, yaml = sampleYaml }: {
  title: string; name: string; close: () => void; empty?: boolean; yaml?: string;
}) {
  return (
    <IosSheet title={title} onClose={close}>
      <p className="ios-detail mb-2 wrap-anywhere">{name}</p>
      {empty ? <p className="text-muted">这份配置暂未生效</p> :
        <textarea className="ios-field ui-code" aria-label="配置内容" rows={13} value={yaml} readOnly spellCheck={false} />}
    </IosSheet>
  );
}

type ImportKind = 'url' | 'file' | 'scan' | 'image' | 'tv' | 'proxy' | 'custom';
type ImportDraft = { name: string; kind: ProfileKind; address: string };

const importOptions: { kind: ImportKind; title: string; icon: typeof Link2; detail: string }[] = [
  { kind: 'url', title: '从链接导入', icon: Link2, detail: '订阅链接或多条分享链接' },
  { kind: 'file', title: '从文件导入', icon: FileUp, detail: 'YAML 配置文件' },
  { kind: 'scan', title: '扫描二维码', icon: ScanLine, detail: '通过相机扫码' },
  { kind: 'image', title: '二维码图片', icon: QrCode, detail: '从本地图片识别链接' },
  { kind: 'tv', title: '从手机发送', icon: ScanLine, detail: '在同一网络发送配置' },
  { kind: 'proxy', title: '本地代理', icon: Server, detail: '填写地址与认证信息' },
  { kind: 'custom', title: '自定义配置', icon: FileCode, detail: '从空白 YAML 创建' },
];

function profileImportChoices(platform: UiPlatform): { kind: ImportKind; label: string; icon: typeof Link2; section: boolean }[] {
  const choices: { kind: ImportKind; label: string; icon: typeof Link2; section: boolean }[] = [
    { kind: isDesktop(platform) ? 'image' : 'scan', label: '二维码', icon: QrCode, section: false },
    { kind: 'file', label: '文件', icon: FileUp, section: false },
    { kind: 'url', label: '链接', icon: CloudDownload, section: false },
  ];
  if (platform === 'tv') choices.push({ kind: 'tv', label: '从手机发送', icon: ScanLine, section: false });
  return [...choices,
    { kind: 'proxy', label: '本地代理', icon: Server, section: true },
    { kind: 'custom', label: '自定义', icon: FileCode, section: false },
  ];
}

function importGroups(kind: ImportKind): FieldGroup[] {
  switch (kind) {
    case 'file':
    case 'image': return [{ title: '所选文件', fields: [
      field('name', '配置名称'), choice('sample', '选择文件', kind === 'file'
        ? ['示例配置.yaml', '办公网络.yaml'] : ['订阅二维码.png', '工作网络二维码.png']),
    ] }];
    case 'proxy': return [{ title: '本地代理', fields: [
      field('name', '名称'), field('address', '代理地址', '127.0.0.1:7890'), field('user', '用户名'), field('password', '密码', '', 'secret'),
    ] }];
    case 'custom': return [{ title: '配置内容', fields: [field('name', '名称'), field('yaml', 'YAML', 'mode: rule\nrules:\n  - MATCH,DIRECT', 'multiline')] }];
    default: return [];
  }
}

function UrlImportSheet({ close, add }: { close: () => void; add: (draft: ImportDraft) => void }) {
  const [bulk, setBulk] = useState(false);
  const [showAge, setShowAge] = useState(false);
  const [address, setAddress] = useState('');
  const [name, setName] = useState('');
  const form = useId();

  return (
    <IosSheet title={bulk ? '批量导入' : '从链接导入'} onClose={close} actions={<>
      <IconAction icon={ListPlus} label={bulk ? '单条导入' : '批量导入'} onClick={() => setBulk(!bulk)} />
      <Button variant="icon" type="submit" form={form} aria-label="添加配置" disabled={!address.trim()}>
        <Check className="size-5" aria-hidden="true" />
      </Button>
    </>}>
      <form id={form} onSubmit={(event) => {
        event.preventDefault();
        if (address.trim()) add({ name: name.trim() || '示例配置', kind: '订阅', address });
      }}>
        <IosGroupedSection>
          <label className="ui-inline-field">
            <span>名称</span>
            <input autoComplete="off" placeholder="可选" value={name} onChange={(event) => setName(event.target.value)} />
          </label>
          {bulk ? (
            <label className="ui-field-row">
              <span>链接</span>
              <textarea className="ios-field" value={address} placeholder="每行一个链接"
                onChange={(event) => setAddress(event.target.value)} rows={4} />
            </label>
          ) : (
            <label className="ui-inline-field">
              <span>链接</span>
              <input inputMode="url" autoComplete="off" placeholder="必填" value={address}
                onChange={(event) => setAddress(event.target.value)} />
            </label>
          )}
          <div className="ui-inline-field">
            <label htmlFor={`${form}-age`}>age 私钥</label>
            <input id={`${form}-age`} type={showAge ? 'text' : 'password'} placeholder="可选" autoComplete="off" />
            <IconAction icon={showAge ? EyeOff : Eye} label={showAge ? '隐藏私钥' : '显示私钥'} onClick={() => setShowAge(!showAge)} />
          </div>
        </IosGroupedSection>
      </form>
    </IosSheet>
  );
}

function ImportSheet({ kind, close, change, add }: {
  kind: ImportKind; close: () => void; change: (kind: ImportKind) => void; add: (draft: ImportDraft) => void;
}) {
  const option = importOptions.find((item) => item.kind === kind);
  if (!option) return null;
  if (kind === 'url') return <UrlImportSheet close={close} add={add} />;
  if (kind === 'scan' || kind === 'tv') {
    return (
      <IosSheet title={option.title} onClose={close}>
        <div className="ui-qr-area">
          <ScanLine className="size-20 text-accent" aria-hidden="true" />
          <span className="ios-detail">{kind === 'tv' ? '待接收配置的界面示例' : '相机取景区域'}</span>
        </div>
        <Button className="mt-3" type="button" onClick={() => change('url')}>手动输入链接</Button>
      </IosSheet>
    );
  }
  return <FormSheet key={kind} title={option.title} close={close} groups={importGroups(kind)}
    action={kind === 'custom' ? '创建' : '添加'} save={(values) => {
      const name = textValue(values, 'name', '').trim() || '示例配置';
      const address = textValue(values, 'address', '');
      const type = kind === 'proxy' ? '本地代理' : kind === 'file' ? '文件' : kind === 'custom' ? '自定义配置' : '订阅';
      add({ name, kind: type, address });
    }} />;
}

export function ProfileImport({ platform, add }: { platform: UiPlatform; add: (draft: ImportDraft) => void }) {
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const kind = importOptions.find((item) => item.kind === params.get('kind'))?.kind;
  const [panel, setPanel] = useState<ImportKind | null>(kind ?? null);
  const to = params.get('from') === 'home' ? '/profiles?from=home' : '/profiles';
  const close = () => {
    if (kind) navigate(to);
    else setPanel(null);
  };
  const options = importOptions.filter(({ kind }) => kind !== 'tv' || platform === 'tv')
    .filter(({ kind }) => kind !== 'scan' || !isDesktop(platform))
    .filter(({ kind }) => kind !== 'image' || isDesktop(platform));

  return (
    <>
      <PageTitle back={{ to, label: '配置' }}>添加配置</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="导入配置">
          {options.filter(({ kind }) => kind !== 'proxy' && kind !== 'custom').map((item) => (
            <ActionRow key={item.kind} icon={item.icon} label={item.title} detail={item.detail}
              onClick={() => setPanel(item.kind)} />
          ))}
        </IosGroupedSection>
        <IosGroupedSection title="新建配置">
          {options.filter(({ kind }) => kind === 'proxy' || kind === 'custom').map((item) => (
            <ActionRow key={item.kind} icon={item.icon} label={item.title} detail={item.detail}
              onClick={() => setPanel(item.kind)} />
          ))}
        </IosGroupedSection>
      </div>
      {panel && <ImportSheet kind={panel} close={close} change={setPanel}
        add={(item) => { add(item); navigate(to); }} />}
    </>
  );
}

export function ProfileDetails({ profiles, replace }: { profiles: Profile[]; replace: (profile: Profile) => void }) {
  const { id } = useParams();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [yamlOpen, setYamlOpen] = useState(false);
  const [form, setForm] = useState<FieldValues>({});
  const profile = profiles.find((item) => item.id === id);
  const from = params.get('from') === 'home' ? '?from=home' : '';
  const back = params.get('from') === 'nodes'
    ? { to: '/nodes', label: '代理' }
    : { to: `/profiles${from}`, label: '配置' };
  if (!profile) return <><PageTitle back={back}>配置详情</PageTitle><p className="ios-detail">找不到这份配置</p></>;

  const url = profile.kind === '订阅';
  const fields: FieldGroup[] = [{ title: profile.kind, fields: [
    field('name', '名称', profile.name),
    ...(url ? [field('address', '订阅链接', profile.address, 'url'), field('age', 'age 私钥', '', 'secret')] : []),
    ...(profile.kind === '本地代理' ? [field('address', '代理地址', profile.address), field('user', '用户名'), field('password', '密码', '', 'secret')] : []),
  ] }];
  if (url) fields.push({ title: '更新', fields: [toggle('automatic', '自动更新', true), field('interval', '更新间隔（分钟）', '60', 'number')] });
  if (profile.kind === '文件') fields.push({ title: '配置文件', fields: [choice('file', '替换为', ['当前文件', '示例配置.yaml'])] });

  return (
    <>
      <PageTitle back={back}>{url ? '编辑订阅' : profile.name}</PageTitle>
      <form className="ios-stack" noValidate onSubmit={(event) => {
        event.preventDefault();
        replace({ ...profile, name: textValue(form, 'name', profile.name), address: textValue(form, 'address', profile.address) });
        navigate(back.to);
      }}>
        <EditorFields groups={fields} values={form} change={(key, value) => setForm({ ...form, [key]: value })} />
        <IosGroupedSection title="配置内容">
          <ActionRow label="编辑 YAML" icon={FileCode} onClick={() => setYamlOpen(true)} />
          <IosGroupLink to={`/profiles/${profile.id}/extend${from}`} icon={FolderOpen}
            label={profile.kind === '自定义配置' ? '自定义配置' : '扩展配置'} />
        </IosGroupedSection>
        <div className="ui-form-actions">
          <Button asChild variant="plain"><Link to={back.to}>取消</Link></Button>
          <Button type="submit">保存</Button>
        </div>
      </form>
      {yamlOpen && <FormSheet title="编辑 YAML" close={() => setYamlOpen(false)} action="保留草稿"
        groups={[{ title: '配置内容', fields: [field('yaml', 'YAML', textValue(form, 'yaml', sampleYaml), 'multiline')] }]}
        save={(values) => { setForm({ ...form, ...values }); setYamlOpen(false); }} />}
    </>
  );
}

const extendModes = ['标准', '脚本', '组合'] as const;
type ExtendMode = typeof extendModes[number];

export function ProfileExtension({ profiles, platform }: { profiles: Profile[]; platform: UiPlatform }) {
  const { id } = useParams();
  const [params] = useSearchParams();
  const [mode, setMode] = useState<ExtendMode>('标准');
  const [values, setValues] = useState<FieldValues>({});
  const [notice, setNotice] = useState(false);
  const profile = profiles.find((item) => item.id === id);
  const from = params.get('from') === 'home' ? '?from=home' : '';
  const back = { to: `/profiles/${id}${from}`, label: '配置详情' };
  if (!profile) return <><PageTitle back={profilesBack}>扩展配置</PageTitle><p className="ios-detail">找不到这份配置</p></>;
  const base = `/profiles/${profile.id}/extend`;
  const change = (key: string, value: string | boolean) => setValues({ ...values, [key]: value });
  const custom = profile.kind === '自定义配置';

  return (
    <>
      <PageTitle back={back}>{custom ? '自定义配置' : '扩展配置'}</PageTitle>
      <div className="ios-stack">
        {!custom && <Segments label="扩展模式" options={extendModes} value={mode} change={(next) => { setMode(next); setNotice(false); }} />}
        {(custom || mode !== '脚本') && <>
          <IosGroupedSection title={custom ? '概要' : '标准扩展'}>
            <IosGroupLink to={`${base}/groups${from}`} label="策略组" />
            <IosGroupLink to={`${base}/proxies${from}`} label="节点" />
            <IosGroupLink to={`${base}/rules${from}`} label={custom ? '规则' : '附加规则'} />
            <IosGroupLink to={`${base}/providers${from}`} label="代理集" />
            <IosGroupLink to={`${base}/rule-sets${from}`} label="规则集" />
            <IosGroupLink to={`${base}/dns${from}`} label="DNS 覆写" />
            {isDesktop(platform) && <IosGroupLink to={`${base}/tun${from}`} label="TUN 覆写" />}
            <IosGroupLink to={`${base}/sniffer${from}`} label="流量嗅探" />
            <IosGroupLink to={`${base}/ntp${from}`} label="NTP" />
          </IosGroupedSection>
          {!custom && <EditorFields values={values} change={change} groups={[{ title: '规则控制', fields: [
            choice('match', 'MATCH-TARGET', ['跟随配置', '代理选择', '直连', '拒绝']),
            toggle('named', '使用命名出口', true),
            toggle('global', '追加全局规则'),
          ] }]} />}
        </>}
        {!custom && mode !== '标准' && <EditorFields values={values} change={change} groups={[{ title: '脚本', fields: [
          choice('script', '选用脚本', ['未选择', '办公规则整理', '订阅清理']),
          field('args', '脚本参数', '', 'multiline'),
        ] }]} />}
        {notice && <p className="ios-detail" role="status">扩展设置已展示为生效状态</p>}
        <div className="ui-form-actions">
          <Button asChild variant="plain"><Link to={back.to}>返回</Link></Button>
          <Button type="button" onClick={() => setNotice(true)}>应用扩展</Button>
        </div>
      </div>
    </>
  );
}
