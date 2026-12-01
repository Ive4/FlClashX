import { Archive, BookOpen, Bug, Check, CodeXml, Database, FileClock, FolderOpen, Globe, Info, Keyboard, Languages, ListFilter, Monitor, Network, Paintbrush, RadioTower, RefreshCw, ShieldAlert, ShieldCheck, SlidersHorizontal, Sun, Wrench } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router';

import appIcon from '../../../../assets/images/icon.png';
import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection } from './components/ios-grouped';
import { PageTitle } from './AppShell';
import { ruleCountLabel } from './ApplicationProxy';
import { Traffic } from './Dashboard';
import { hasPackages, hasProcessRules, isDesktop, type UiPlatform } from './sample-data';
import { settingForm } from './settings-catalog';
import { ActionRow, EditorFields, FormSheet, PopupMenu, ToggleRow, choice, field, homeBack, settingsBack, textValue, toggle, type FieldValues } from './view';

const languages = ['跟随系统', 'English', 'Español', 'Français', '日本語', '한국어', 'Русский', '简体中文'];
const themes = ['跟随系统', '浅色', '深色'] as const;
export type Theme = typeof themes[number];
export type Appearance = {
  theme: Theme; scale: string; color: string; font: string; pureBlack: boolean;
  reduceMotion: boolean; reduceTransparency: boolean; animation: boolean; glass: boolean;
};
export const appearanceDefaults: Appearance = {
  theme: '跟随系统', scale: '100%', color: '系统蓝', font: '系统字体', pureBlack: false,
  reduceMotion: false, reduceTransparency: false, animation: true, glass: true,
};
export type SettingsValues = Record<string, FieldValues>;

const advancedBack = { to: '/settings/advanced', label: '进阶配置' };
const generalBack = { to: '/settings/general', label: '常规' };
const networkBack = { to: '/settings/network', label: '网络' };
const appearanceBack = { to: '/settings/appearance', label: '主题' };
const aboutBack = { to: '/settings/about', label: '关于' };

export function Settings({ platform, ruleCount, theme, language, changeLanguage, logging, developer }: {
  platform: UiPlatform; ruleCount: number; theme: Theme; language: string; changeLanguage: (value: string) => void;
  logging: boolean; developer: boolean;
}) {
  const [languageAnchor, setLanguageAnchor] = useState<DOMRect | null>(null);
  const access = hasPackages(platform) || hasProcessRules(platform) || platform === 'managed-ios';
  return (
    <>
      <PageTitle>设置</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection>
          <IosGroupLink to="/settings/records/recent" icon={FileClock} label="请求" />
          <IosGroupLink to="/settings/records/dns" icon={RadioTower} label="DNS 查询" />
          <IosGroupLink to="/settings/resources" icon={Database} label="资源" />
          {logging && <IosGroupLink to="/settings/records/logs" icon={ListFilter} label="日志" />}
        </IosGroupedSection>
        <IosGroupedSection title="设置">
          <ActionRow icon={Languages} label="语言" value={language} down aria-haspopup="menu"
            onClick={(event) => setLanguageAnchor(event.currentTarget.getBoundingClientRect())} />
          <IosGroupLink to="/settings/appearance" icon={Paintbrush} label="主题" trailing={<span className="ios-detail">{theme}</span>} />
          <IosGroupLink to="/settings/backup" icon={Archive} label="备份与恢复" />
          {isDesktop(platform) && <IosGroupLink to="/settings/shortcuts" icon={Keyboard} label="快捷键管理" />}
          {access && <IosGroupLink className="overview-link" to="/settings/applications" icon={ShieldCheck} label="应用代理"
            trailing={<span className="ios-detail overview-value">{ruleCountLabel(ruleCount)}</span>} />}
          <IosGroupLink to="/settings/advanced" icon={Wrench} label="进阶配置" />
          <IosGroupLink to="/settings/custom-resources" icon={FolderOpen} label="自定义配置资源" />
          <IosGroupLink to="/settings/general" icon={SlidersHorizontal} label="常规" />
        </IosGroupedSection>
        <IosGroupedSection title="其他">
          <IosGroupLink to="/settings/disclaimer" icon={ShieldAlert} label="免责声明" />
          {developer && <IosGroupLink to="/settings/developer" icon={Bug} label="开发者选项" />}
          <IosGroupLink to="/settings/about" icon={Info} label="关于" />
        </IosGroupedSection>
      </div>
      {languageAnchor && <PopupMenu title="语言" anchor={languageAnchor} close={() => setLanguageAnchor(null)}
        options={languages.map((option) => ({ label: option, selected: language === option, action: () => {
          changeLanguage(option);
          setLanguageAnchor(null);
        } }))} />}
    </>
  );
}

export function Language({ language, change }: { language: string; change: (language: string) => void }) {
  const navigate = useNavigate();
  return (
    <>
      <PageTitle back={settingsBack}>语言</PageTitle>
      <IosGroupedSection>
        {languages.map((option) => <ActionRow key={option} label={option} value={option === language ? '当前' : undefined}
          aria-pressed={option === language} onClick={() => { change(option); navigate('/settings'); }} />)}
      </IosGroupedSection>
    </>
  );
}

function ThemeMiniature({ surface }: { surface?: 'split' | 'dark' | 'light' | 'black' }) {
  return (
    <span className="ui-theme-mini" data-surface={surface} aria-hidden="true">
      <span className="ui-theme-mini-title"><i /><i /></span>
      <span className="ui-theme-mini-hero"><i /><i /><i /></span>
      <span className="ui-theme-mini-traffic">
        <i />
        <svg viewBox="0 0 120 32" preserveAspectRatio="none">
          <path d="M0 24 Q8 14 16 25 T32 22 T48 21 T64 22 T80 15 T96 23 T120 18" />
          <path d="M0 18 Q8 31 16 18 T32 14 T48 17 T64 12 T80 19 T96 12 T120 13" />
        </svg>
      </span>
      <span className="ui-theme-mini-modes"><i /><i /><i /></span>
      <span className="ui-theme-mini-row"><i /><i /></span>
      <span className="ui-theme-mini-row"><i /></span>
      <span className="ui-theme-mini-row"><i /></span>
      <span className="ui-theme-mini-dock"><i /><i /><i /><i /></span>
    </span>
  );
}

function ThemeChoice({ label, surface, selected, select }: {
  label: string; surface: 'split' | 'light' | 'dark' | 'black'; selected: boolean; select: () => void;
}) {
  return (
    <button className="ios-tile ios-interactive ui-theme-choice" type="button" aria-pressed={selected} onClick={select}>
      <span className="ui-theme-thumbnail"><ThemeMiniature surface={surface} /></span>
      <span className="ios-tile-label"><span className="font-medium">{label}</span></span>
      {selected && <Check className="size-5 shrink-0 text-accent" aria-hidden="true" />}
    </button>
  );
}

export function AppearancePage({ value, change }: { value: Appearance; change: (value: Appearance) => void }) {
  const options = [
    { title: '主题色彩', fields: [
      choice('color', '强调色', ['系统蓝', '松石绿', '紫罗兰']),
    ] },
    { title: '标签栏', fields: [
      toggle('animation', '标签切换动画', true),
      toggle('glass', '液态玻璃', true, '应用于底部导航'),
    ] },
    { title: '字体', fields: [choice('font', '字体', ['系统字体', '等宽字体'])] },
    { title: '文字缩放', fields: [choice('scale', '文本大小', ['100%', '125%', '150%', '175%', '200%'])] },
    { title: '辅助显示', fields: [
      toggle('reduceTransparency', '减少透明度'),
      toggle('reduceMotion', '减少动态效果'),
    ] },
  ];

  return (
    <>
      <PageTitle back={settingsBack}>主题</PageTitle>
      <div className="ios-stack ui-appearance">
        <Link className="ios-card ui-appearance-preview" to="/settings/appearance/preview" aria-label="主题预览">
          <ThemeMiniature />
        </Link>
        <IosGroupedSection title="主题模式" titleIcon={Sun}>
          <ThemeChoice surface="split" label="自动" selected={value.theme === '跟随系统'}
            select={() => change({ ...value, theme: '跟随系统' })} />
          <ThemeChoice surface="light" label="浅色" selected={value.theme === '浅色'}
            select={() => change({ ...value, theme: '浅色' })} />
          <ThemeChoice surface="dark" label="深色" selected={value.theme === '深色'}
            select={() => change({ ...value, theme: '深色' })} />
        </IosGroupedSection>
        <IosGroupedSection title="纯黑模式" titleIcon={Monitor}>
          <ThemeChoice surface="dark" label="标准" selected={!value.pureBlack}
            select={() => change({ ...value, pureBlack: false })} />
          <ThemeChoice surface="black" label="纯黑" selected={value.pureBlack}
            select={() => change({ ...value, pureBlack: true })} />
        </IosGroupedSection>
        <EditorFields groups={options} values={value} change={(key, next) => change({ ...value, [key]: next })} />
        <IosGroupedSection><ActionRow label="恢复默认外观" onClick={() => change(appearanceDefaults)} /></IosGroupedSection>
      </div>
    </>
  );
}

export function ThemePreview() {
  return (
    <>
      <PageTitle back={appearanceBack}>主题预览</PageTitle>
      <div className="ios-stack">
        <Traffic connected />
        <IosGroupedSection title="列表与文字">
          {['连接状态', '当前配置', '策略组', 'DNS 查询', '最近连接', '快捷控制', '请求记录'].map((label) => (
            <IosGroupTile key={label} label={label} detail="次要字段与说明文字" trailing={<span className="ios-detail tabular-nums">86 ms</span>} />
          ))}
        </IosGroupedSection>
        <section className="ui-preview-dark">
          <h2 className="font-semibold">深色区域</h2>
          <IosGroupedSection>
            <IosGroupTile label="东京 · 企业专线" detail="长名称与延迟" trailing={<span className="tabular-nums">94 ms</span>} />
            <IosGroupTile label="网络质量" detail="出站代理运行中" />
            <IosGroupTile label="页面末项" detail="可滚动至导航上方" />
          </IosGroupedSection>
        </section>
      </div>
    </>
  );
}

export function GeneralSettings({ platform, values, onSave }: FormProps) {
  const ua = textValue(values.subscription ?? {}, 'ua', '默认');
  const mixed = textValue(values.inbounds ?? {}, 'mixed', '7890');
  const update = (section: string, key: string, value: FieldValues[string]) => {
    onSave(section, { ...values[section], [key]: value });
  };
  const startupFields = settingForm('startup', platform)?.groups[0]?.fields ?? [];
  const logs = settingForm('logging', platform)?.groups[0]?.fields ?? [];

  return (
    <>
      <PageTitle back={settingsBack}>常规</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="启动与后台">
          {(platform === 'harmony' || platform === 'android') && <IosGroupLink to="/settings/startup" label="轻量模式"
            trailing={<span className="ios-detail">{textValue(values.startup ?? {}, 'delay', '10')} 分钟</span>} />}
          {startupFields.filter((field) => field.kind === 'toggle' && field.id !== 'lightweight').map((field) => (
            <ToggleRow key={field.id} label={field.label} checked={Boolean(values.startup?.[field.id] ?? field.initial)}
              change={(next) => update('startup', field.id, next)} />
          ))}
          <IosGroupLink to="/settings/on-demand" label="按需运行" trailing={<span className="ios-detail">{values['on-demand']?.enable ? '开启' : '关闭'}</span>} />
          {platform === 'android' && <IosGroupLink to="/settings/on-demand" label="电池优化" detail="设备授权" />}
        </IosGroupedSection>
        <IosGroupedSection title="请求与更新">
          <IosGroupLink to="/settings/resources/user-agents?from=general" label="User-Agent" trailing={<span className="ios-detail">{ua}</span>} />
          <ToggleRow label="验证证书" checked={!values.subscription?.tls} change={(next) => update('subscription', 'tls', !next)} />
          <IosGroupLink to="/settings/subscription" label="订阅下载" />
        </IosGroupedSection>
        <IosGroupedSection title="入站">
          <IosGroupLink to="/settings/inbounds" label="端口" trailing={<span className="ios-detail tabular-nums">{mixed}</span>} />
          <ToggleRow label="允许局域网连接" checked={values.inbounds?.allowLan === true} change={(next) => update('inbounds', 'allowLan', next)} />
          <IosGroupLink to="/settings/inbounds" label="外部控制器" />
          <ToggleRow label="身份认证" checked={values.inbounds?.auth === true} change={(next) => update('inbounds', 'auth', next)} />
        </IosGroupedSection>
        <IosGroupedSection title="连接">
          <IosGroupLink to="/settings/core-options" label="连接与内核" />
          <ToggleRow label="切换配置时关闭连接" checked={values['core-options']?.autoClose === true}
            change={(next) => update('core-options', 'autoClose', next)} />
          <ToggleRow label="仅统计代理流量" checked={values['core-options']?.proxyOnlyStats === true}
            change={(next) => update('core-options', 'proxyOnlyStats', next)} />
        </IosGroupedSection>
        <IosGroupedSection title="内核">
          <IosGroupLink to="/settings/core-options" label="Hosts" />
          <ToggleRow label="追加系统 DNS" checked={values['core-options']?.systemDns === true}
            change={(next) => update('core-options', 'systemDns', next)} />
        </IosGroupedSection>
        <EditorFields groups={[{ title: '日志与诊断', fields: logs.filter((field) => field.id !== 'limit') }]}
          values={values.logging ?? {}} change={(key, next) => update('logging', key, next)} />
      </div>
    </>
  );
}

export function AdvancedSettings() {
  return (
    <>
      <PageTitle back={settingsBack}>进阶配置</PageTitle>
      <IosGroupedSection>
        <IosGroupLink to="/settings/network" icon={Network} label="网络" />
        <IosGroupLink to="/settings/dns" icon={RadioTower} label="DNS" />
        <IosGroupLink to="/settings/resources/rules?from=advanced" icon={ListFilter} label="附加规则" />
        <IosGroupLink to="/settings/resources/scripts?from=advanced" icon={CodeXml} label="脚本" />
      </IosGroupedSection>
    </>
  );
}

type FormProps = { platform: UiPlatform; values: SettingsValues; onSave: (key: string, value: FieldValues) => void };

export function SettingsFormPage({ platform, values, onSave }: FormProps) {
  const { page = '' } = useParams();
  const [params] = useSearchParams();
  const form = settingForm(page, platform);
  const generalItems = ['startup', 'on-demand', 'inbounds', 'subscription', 'core-options', 'logging'];
  const back = params.get('from') === 'home' ? homeBack
    : params.get('from') === 'network' ? networkBack
      : generalItems.includes(page) ? generalBack : page === 'updates' ? aboutBack
        : page === 'developer' ? settingsBack : advancedBack;
  if (!form) return <><PageTitle back={settingsBack}>设置</PageTitle><p className="ios-detail">找不到这项设置</p></>;

  return <OptionsEditor key={page} title={form.title} groups={form.groups} note={form.note} back={back}
    initial={values[page] ?? {}} save={(next) => onSave(page, next)} extras={
      <>
        {page === 'network' && <IosGroupedSection>
          {isDesktop(platform) && <IosGroupLink to="/settings/tun?from=network" label="虚拟网卡" />}
          <IosGroupLink to="/settings/sniffer?from=network" label="流量嗅探" />
          <IosGroupLink to="/settings/ntp?from=network" label="NTP" />
        </IosGroupedSection>}
        {page === 'dns' && <IosGroupedSection><IosGroupLink to="/settings/records/dns?from=dns" label="DNS 查询" /></IosGroupedSection>}
        {page === 'on-demand' && <IosGroupedSection>
          <IosGroupTile label="位置权限" detail={platform === 'harmony' ? '当前场景未提供网络名称' : '待系统授权'} />
        </IosGroupedSection>}
      </>
    } />;
}

type OptionsEditorProps = {
  title: string; groups: NonNullable<ReturnType<typeof settingForm>>['groups'];
  note?: string | undefined; back: typeof settingsBack; initial: FieldValues;
  save: (values: FieldValues) => void; extras?: ReactNode;
};

export function OptionsEditor({ title, groups, note, back, initial, save, extras }: OptionsEditorProps) {
  const [draft, setDraft] = useState(initial);
  const [result, setResult] = useState<string>();
  const changed = JSON.stringify(draft) !== JSON.stringify(initial);

  function edit(key: string, value: string | boolean) {
    setResult(undefined);
    setDraft({ ...draft, [key]: value });
  }

  return (
    <>
      <PageTitle back={back}>{title}</PageTitle>
      <form className="ios-stack" noValidate onSubmit={(event) => {
        event.preventDefault();
        save(draft);
        setResult('已保存 · 示例');
      }}>
        <EditorFields groups={groups} values={draft} change={edit} />
        {note && <p className="ios-detail">{note}</p>}
        {extras}
        {title === '更新' && <IosGroupedSection><ActionRow label="检查更新" icon={RefreshCw}
          onClick={() => setResult('当前已是最新版本 · 示例')} /></IosGroupedSection>}
        {result && <p className="ios-detail" role="status">{result}</p>}
        <div className="ui-form-actions">
          <Button type="button" variant="plain" disabled={!changed} onClick={() => { setDraft(initial); setResult(undefined); }}>取消更改</Button>
          <Button type="submit" disabled={!changed}>保存</Button>
        </div>
      </form>
    </>
  );
}

export function Shortcuts() {
  const [records, setRecords] = useState([{ action: '启动或停止代理', keys: 'Ctrl + Shift + F' }]);
  const [editor, setEditor] = useState<{ index: number } | null>(null);
  const record = editor ? records[editor.index] : undefined;

  return (
    <>
      <PageTitle back={settingsBack}>快捷键管理</PageTitle>
      <IosGroupedSection title="全局快捷键">
        {records.map((item, index) => <ActionRow key={index} label={item.action} value={item.keys} onClick={() => setEditor({ index })} />)}
        <ActionRow label="添加快捷键" icon={Keyboard} onClick={() => setEditor({ index: records.length })} />
      </IosGroupedSection>
      {editor && <FormSheet title={record ? '编辑快捷键' : '添加快捷键'} close={() => setEditor(null)} groups={[{ title: '快捷键', fields: [
        choice('action', '动作', ['启动或停止代理', '显示或隐藏窗口', '切换出站模式'], record?.action),
        field('keys', '组合键', record?.keys),
      ] }]} save={(values) => {
        const next = [...records];
        next[editor.index] = { action: textValue(values, 'action', record?.action ?? '启动或停止代理'), keys: textValue(values, 'keys', record?.keys ?? '待录入') };
        setRecords(next);
        setEditor(null);
      }} note={record && <Button type="button" variant="plain" className="text-error" onClick={() => {
        setRecords(records.filter((_, index) => index !== editor.index)); setEditor(null);
      }}>移除快捷键</Button>} />}
    </>
  );
}

export function About({ developer, changeDeveloper }: { developer: boolean; changeDeveloper: (value: boolean) => void }) {
  const [versionTaps, setVersionTaps] = useState(0);
  const [external, setExternal] = useState<string>();

  return (
    <>
      <PageTitle back={settingsBack}>关于</PageTitle>
      <div className="ios-stack">
        <div className="ui-about-brand">
          <img src={appIcon} width="66" height="66" alt="" />
          <p className="text-xl font-semibold">FlClash</p>
          <Button type="button" variant="plain" onClick={() => {
            const count = versionTaps + 1;
            setVersionTaps(count);
            if (count === 7) changeDeveloper(true);
          }}>版本 0.1.0</Button>
        </div>
        <IosGroupedSection>
          <IosGroupLink to="/settings/updates" label="更新" icon={RefreshCw} />
          <IosGroupLink to="/settings/disclaimer" label="免责声明" icon={BookOpen} />
          <ActionRow label="项目仓库" icon={Globe} onClick={() => setExternal('github.com/Ive4/FlClashX')} />
          <ActionRow label="Telegram" icon={Globe} onClick={() => setExternal('t.me/FlClash')} />
          <IosGroupTile label="开源许可证" detail="GPL-3.0" />
        </IosGroupedSection>
        {external && <p role="status" className="ios-detail wrap-anywhere">{external}</p>}
        {developer && <IosGroupedSection><IosGroupLink to="/settings/developer" label="开发者选项" icon={Bug} /></IosGroupedSection>}
      </div>
    </>
  );
}

export function DisclaimerPage({ firstLaunch = false }: { firstLaunch?: boolean }) {
  return (
    <>
      <PageTitle back={firstLaunch ? undefined : settingsBack}>免责声明</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title="软件性质">
          <IosGroupTile label="FlClash" detail="开源网络代理客户端，提供配置管理、规则分流与流量转发。" />
        </IosGroupedSection>
        <IosGroupedSection title="第三方配置">
          <IosGroupTile label="配置来源" detail="请核对所导入的订阅、节点和配置来源，并遵守适用法律。" />
        </IosGroupedSection>
        <IosGroupedSection title="许可">
          <IosGroupTile label="GPL-3.0" detail="软件按现状提供，第三方组件遵循各自的许可。" />
        </IosGroupedSection>
        {firstLaunch && <div className="ui-form-actions">
          <Button type="button" variant="plain" disabled>退出应用</Button>
          <Button asChild><Link to="/home">同意并继续</Link></Button>
        </div>}
      </div>
    </>
  );
}
