import { Archive, Cloud, Database, Ellipsis, FileArchive, FileDown, LockKeyhole, Plus, ShieldAlert } from 'lucide-react';
import { useState } from 'react';
import { useParams, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { PageTitle } from './AppShell';
import { ActionMenu, ActionRow, ConfirmSheet, EditorFields, FormSheet, IconAction, choice, field, settingsBack, textValue, toggle, type FieldGroup, type FieldValues } from './view';

const providerNames = { local: '本地备份', webdav: 'WebDAV', github: 'GitHub', gitee: 'Gitee' };
type Provider = keyof typeof providerNames;
const cloudProviders = ['webdav', 'github', 'gitee'] as const;
type CloudProvider = typeof cloudProviders[number];
type BackupRecord = { id: string; name: string; size: string; date: string; bad?: boolean };
export type BackupBindings = Record<CloudProvider, boolean>;

const backupBack = { to: '/settings/backup', label: '备份与恢复' };
const examples: BackupRecord[] = [
  { id: 'today', name: 'FlClash-2026-12-01.xz', size: '84 KB', date: '2026-12-01 14:24' },
  { id: 'weekly', name: 'FlClash-2026-11-27.xz', size: '67 KB', date: '2026-11-27 10:06' },
  { id: 'bad', name: '损坏示例.xz', size: '3 KB', date: '2026-11-20 09:12', bad: true },
];

function providerName(input: string | undefined): Provider {
  if (input === 'webdav' || input === 'github' || input === 'gitee') return input;
  return 'local';
}

export function BackupHome({ bindings }: { bindings: BackupBindings }) {
  return (
    <>
      <PageTitle back={settingsBack}>备份与恢复</PageTitle>
      <div className="ios-stack">
        {(['github', 'gitee', 'webdav'] as const).map((provider) => (
          <IosGroupedSection key={provider} title={provider === 'webdav' ? '远程' : providerNames[provider]}>
            <IosGroupLink to={`/settings/backup/${provider}`} icon={Cloud} label={providerNames[provider]}
              trailing={<span className="ios-detail">{bindings[provider] ? '已连接' : '绑定'}</span>} />
          </IosGroupedSection>
        ))}
        <IosGroupedSection title="本地">
          <IosGroupLink to="/settings/backup/local?operation=backup" icon={Archive} label="备份" />
          <IosGroupLink to="/settings/backup/local?operation=restore" icon={FileDown} label="恢复" />
          <IosGroupLink to="/settings/backup/local" icon={FileArchive} label="本地备份" />
        </IosGroupedSection>
      </div>
    </>
  );
}

type RestoreStep = 'choose' | 'review' | 'done';

function RestoreSheet({ backup, close }: { backup?: BackupRecord | undefined; close: () => void }) {
  const [step, setStep] = useState<RestoreStep>(backup ? 'review' : 'choose');
  const [selected, setSelected] = useState(backup ?? examples[0]);
  const [options, setOptions] = useState<FieldValues>({});
  const title = step === 'choose' ? '选择备份' : step === 'review' ? '恢复预览' : '恢复结果';

  return (
    <IosSheet title={title} onClose={close}>
      <div className="ios-stack">
        {step === 'choose' && <IosGroupedSection title="示例文件">
          {examples.map((item) => <ActionRow key={item.id} label={item.name} detail={item.date} value={item.size} onClick={() => {
            setSelected(item); setStep('review');
          }} />)}
        </IosGroupedSection>}
        {step === 'review' && selected && <>
          <IosGroupedSection title="所选备份">
            <IosGroupTile label={selected.name} icon={FileArchive} detail={selected.date} />
            <ActionRow label="更换备份" onClick={() => setStep('choose')} />
          </IosGroupedSection>
          {selected.bad ? <IosGroupedSection title="无法打开归档">
            <IosGroupTile label="文件损坏" detail="选择其他备份后再预览。" icon={ShieldAlert} />
          </IosGroupedSection> : <>
            <IosGroupedSection title="可恢复内容">
              <IosGroupTile label="生效配置" detail="日常网络、工作网络" />
              <IosGroupTile label="应用分流" detail="3 条规则" />
              <IosGroupTile label="外观与设置" detail="主题、字号、仪表盘布局" />
            </IosGroupedSection>
            <EditorFields values={options} change={(key, value) => setOptions({ ...options, [key]: value })} groups={[
              { title: '恢复方式', fields: [
                choice('scope', '恢复范围', ['全部', '仅配置', '仅设置']),
                choice('conflict', '遇到同名内容', ['保留现有项目', '覆盖', '保留两份']),
              ] },
            ]} />
          </>}
          <div className="ui-form-actions">
            <Button type="button" variant="plain" onClick={close}>取消</Button>
            <Button type="button" disabled={!!selected.bad} onClick={() => setStep('done')}>确认恢复</Button>
          </div>
        </>}
        {step === 'done' && <>
          <IosGroupedSection>
            <IosGroupTile label="恢复完成" detail={`${textValue(options, 'scope', '全部')} · 示例结果`} />
          </IosGroupedSection>
          <div className="ui-form-actions"><Button type="button" onClick={close}>完成</Button></div>
        </>}
      </div>
    </IosSheet>
  );
}

type Panel =
  | { kind: 'backup' | 'bind' | 'authorize' | 'unbind' | 'legacy' }
  | { kind: 'restore'; record?: BackupRecord | undefined }
  | { kind: 'menu' | 'remove'; record: BackupRecord };

function bindingFields(provider: CloudProvider): FieldGroup[] {
  if (provider === 'webdav') return [{ title: '连接', fields: [
    choice('service', '服务商', ['自定义 WebDAV', '坚果云', 'Nextcloud']),
    field('address', '服务器地址', 'https://webdav.example/FlClash', 'url'),
    field('user', '用户名'), field('pass', '应用密码', '', 'secret'),
    field('folder', '备份目录', '/FlClash'),
  ] }];
  return [{ title: '访问令牌', fields: [
    field('account', '账号'), field('token', '个人访问令牌', '', 'secret'),
    field('label', '备份名称', 'FlClash 备份'),
  ] }];
}

export function BackupProvider({ bindings, setBinding }: { bindings: BackupBindings; setBinding: (provider: CloudProvider, state: boolean) => void }) {
  const { provider: parameter } = useParams();
  const [params] = useSearchParams();
  const provider = providerName(parameter);
  const operation = params.get('operation');
  const initialPanel: Panel | null = provider === 'local' && (operation === 'backup' || operation === 'restore')
    ? { kind: operation } : null;
  return <ProviderPage key={provider} provider={provider} bindings={bindings} setBinding={setBinding} initialPanel={initialPanel} />;
}

function ProviderPage({ provider, bindings, setBinding, initialPanel }: {
  provider: Provider; bindings: BackupBindings; setBinding: (provider: CloudProvider, state: boolean) => void;
  initialPanel: Panel | null;
}) {
  const local = provider === 'local';
  const connected = local || bindings[provider];
  const [items, setItems] = useState(examples);
  const [sequence, setSequence] = useState(1);
  const [panel, setPanel] = useState(initialPanel);
  const [notice, setNotice] = useState<string>();
  const close = () => setPanel(null);
  const title = providerNames[provider];

  return (
    <>
      <PageTitle back={backupBack} actions={connected && <IconAction icon={Plus} label="创建备份" onClick={() => setPanel({ kind: 'backup' })} />}>
        {title}
      </PageTitle>
      <div className="ios-stack">
        {!local && <IosGroupedSection title="连接">
          <IosGroupTile label="账户状态" icon={LockKeyhole} detail={connected ? '已连接 · 示例' : '尚未连接'} />
          <ActionRow label={connected ? '编辑连接' : provider === 'webdav' ? '绑定 WebDAV' : '使用访问令牌'} onClick={() => setPanel({ kind: 'bind' })} />
          {!connected && provider !== 'webdav' && <ActionRow label="浏览器授权" onClick={() => setPanel({ kind: 'authorize' })} />}
          {connected && <ActionRow label="解除绑定" data-danger onClick={() => setPanel({ kind: 'unbind' })} />}
        </IosGroupedSection>}
        {connected && <>
          <IosGroupedSection title="备份">
            <ActionRow label={local ? '备份到文件' : '上传备份'} icon={Archive} onClick={() => setPanel({ kind: 'backup' })} />
            <ActionRow label="从备份恢复" icon={FileDown} onClick={() => setPanel({ kind: 'restore' })} />
            {local && <ActionRow label="恢复旧版加密订阅" icon={Database} onClick={() => setPanel({ kind: 'legacy' })} />}
          </IosGroupedSection>
          <IosGroupedSection title={local ? '本地文件' : '远端备份'}>
            {items.length ? items.map((record) => (
              <div className="ios-tile" key={record.id}>
                <span className="ios-icon-tile"><FileArchive className="size-4" aria-hidden="true" /></span>
                <div className="ios-tile-label">
                  <span className="block font-medium wrap-anywhere">{record.name}</span>
                  <span className="ios-detail block tabular-nums">{record.date} · {record.size}</span>
                </div>
                <IconAction icon={Ellipsis} label={`更多操作，${record.name}`} onClick={() => setPanel({ kind: 'menu', record })} />
              </div>
            )) : <IosGroupTile label="暂无备份" />}
          </IosGroupedSection>
        </>}
        {notice && <p className="ios-detail" role="status">{notice}</p>}
      </div>
      {panel?.kind === 'bind' && !local && <FormSheet title={`连接 ${title}`} groups={bindingFields(provider)} close={close} action="连接"
        save={() => { setBinding(provider, true); setNotice('连接成功 · 示例'); close(); }} />}
      {panel?.kind === 'authorize' && !local && <ConfirmSheet title={`${title} 授权`} close={close} action="展示授权结果"
        confirm={() => { setBinding(provider, true); setNotice('授权完成 · 示例'); close(); }}>浏览器授权后返回此页查看连接结果。</ConfirmSheet>}
      {panel?.kind === 'unbind' && !local && <ConfirmSheet title="解除绑定" close={close} action="解除绑定" danger
        confirm={() => { setBinding(provider, false); setNotice('已解除绑定 · 示例'); close(); }}>移除当前账户连接。远端备份可在重新连接后查看。</ConfirmSheet>}
      {panel?.kind === 'backup' && <FormSheet title={local ? '备份到文件' : '上传备份'} close={close} action="备份" groups={[
        { title: '备份内容', fields: [
          choice('scope', '备份范围', ['全部', '仅配置', '仅设置']),
          field('name', '文件名', 'FlClash-示例.xz'),
          toggle('replace', '替换同名备份'),
        ] },
      ]} save={(values) => {
        const name = textValue(values, 'name', 'FlClash-示例.xz');
        const next: BackupRecord = { id: `backup-${sequence}`, name, date: '刚刚 · 示例', size: '84 KB' };
        setItems([next, ...(values.replace ? items.filter((item) => item.name !== name) : items)]);
        setSequence(sequence + 1);
        setNotice('备份完成 · 示例'); close();
      }} />}
      {panel?.kind === 'restore' && <RestoreSheet backup={panel.record} close={close} />}
      {panel?.kind === 'legacy' && <FormSheet title="恢复旧版加密订阅" close={close} action="预览" groups={[
        { title: '旧版数据', fields: [choice('file', '数据库文件', ['FlClash-旧版.db']), field('age', 'age 私钥', '', 'secret')] },
      ]} save={() => setPanel({ kind: 'restore', record: examples[0] })} />}
      {panel?.kind === 'menu' && panel.record && <ActionMenu title={panel.record.name} close={close} options={[
        { label: '预览与恢复', action: () => setPanel({ kind: 'restore', record: panel.record }) },
        { label: '下载备份', action: () => { setNotice('下载备份反馈示例'); close(); } },
        { label: '删除备份', danger: true, action: () => setPanel({ kind: 'remove', record: panel.record }) },
      ]} />}
      {panel?.kind === 'remove' && panel.record && <ConfirmSheet title="删除备份" close={close} action="确认删除" danger
        confirm={() => { setItems(items.filter((item) => item.id !== panel.record.id)); close(); }}>删除「{panel.record.name}」？</ConfirmSheet>}
    </>
  );
}
