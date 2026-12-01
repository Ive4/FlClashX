import { ArrowDown, ArrowUp, CodeXml, Database, Ellipsis, FileJson, Layers3, ListFilter, Plus, RefreshCw, Server } from 'lucide-react';
import { useState } from 'react';
import { useParams, useSearchParams } from 'react-router';

import { Button } from './components/button';
import { IosGroupLink, IosGroupTile, IosGroupedSection } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { Switch } from './components/switch';
import { useContextPress } from './components/use-context-press';
import { PageTitle } from './AppShell';
import { resourcePage, type ResourceItem } from './resource-catalog';
import { OptionsEditor } from './Settings';
import { settingForm } from './settings-catalog';
import type { UiPlatform } from './sample-data';
import { ActionMenu, ActionRow, ConfirmSheet, EditorFields, FormSheet, IconAction, field, settingsBack, textValue, type Back, type FieldValues } from './view';

const resourceBack = { to: '/settings/resources', label: '资源' };
const customBack = { to: '/settings/custom-resources', label: '自定义配置资源' };

export function ResourcesHome({ custom = false }: { custom?: boolean }) {
  const from = custom ? '?from=custom' : '';
  return (
    <>
      <PageTitle back={settingsBack}>{custom ? '自定义配置资源' : '资源'}</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection title={custom ? '本地配置' : '数据来源'}>
          {!custom && <IosGroupLink to="/settings/resources/geo" label="地理数据" icon={Database} detail="MMDB、ASN、GeoIP、GeoSite" />}
          {custom && <IosGroupLink to={`/settings/resources/proxies${from}`} label="节点" icon={Server} />}
          <IosGroupLink to={`/settings/resources/providers${from}`} label="代理集" icon={Layers3} />
          <IosGroupLink to={`/settings/resources/rule-sets${from}`} label="规则集" icon={ListFilter} />
        </IosGroupedSection>
        <IosGroupedSection title="扩展">
          <IosGroupLink to={`/settings/resources/scripts${from}`} label="脚本" icon={CodeXml} />
          <IosGroupLink to={`/settings/resources/filters${from}`} label="筛选器" icon={ListFilter} />
          <IosGroupLink to={`/settings/resources/icons${from}`} label="图标集" icon={FileJson} />
        </IosGroupedSection>
      </div>
    </>
  );
}

type Panel =
  | { kind: 'menu' | 'edit' | 'preview' | 'remove' | 'members'; item: ResourceItem }
  | { kind: 'add' | 'sort' | 'import-link' | 'import-file' };

function Members({ item, close, save }: { item: ResourceItem; close: () => void; save: (names: string) => void }) {
  const options = [
    { title: '本地代理', names: ['办公节点 01', '本地代理', 'DIRECT'] },
    { title: '策略组', names: ['代理选择', '通讯组'] },
    { title: '代理集', names: ['工作节点集'] },
  ];
  const [selected, setSelected] = useState(textValue(item.values, 'members', '').split(',').filter(Boolean));
  const [filter, setFilter] = useState<FieldValues>({});

  return (
    <IosSheet title="选择成员" onClose={close}>
      <div className="ios-stack">
        {options.map(({ title, names }) => (
          <IosGroupedSection title={title} key={title}>
            {names.map((name) => (
              <div key={name} className="ios-tile">
                <span className="ios-tile-label">{name}</span>
                <Switch aria-label={`选择${name}`} checked={selected.includes(name)}
                  onCheckedChange={(checked) => setSelected(checked ? [...selected, name] : selected.filter((old) => old !== name))} />
              </div>
            ))}
          </IosGroupedSection>
        ))}
        <EditorFields groups={[{ title: '过滤', fields: [field('filter', '筛选'), field('exclude', '排除')] }]} values={filter}
          change={(id, value) => setFilter({ ...filter, [id]: value })} />
        <div className="ui-form-actions">
          <Button type="button" variant="plain" onClick={close}>取消</Button>
          <Button type="button" onClick={() => save(selected.join(','))}>保存成员</Button>
        </div>
      </div>
    </IosSheet>
  );
}

function ResourceEditor({ item, description, save, close }: {
  item: ResourceItem | undefined; description: NonNullable<ReturnType<typeof resourcePage>>;
  save: (values: FieldValues) => void; close: () => void;
}) {
  const [values, setValues] = useState(item?.values ?? {});
  return (
    <IosSheet title={item ? `编辑${description.item}` : `添加${description.item}`} onClose={close}>
      <form className="ios-stack" noValidate onSubmit={(event) => { event.preventDefault(); save(values); }}>
        <EditorFields groups={description.form(values)} values={values} change={(id, value) => setValues({ ...values, [id]: value })} />
        <div className="ui-form-actions">
          <Button type="button" variant="plain" onClick={close}>取消</Button>
          <Button type="submit">保存</Button>
        </div>
      </form>
    </IosSheet>
  );
}

function ResourceWorkspace({ kind, description, back }: { kind: string; description: NonNullable<ReturnType<typeof resourcePage>>; back: Back }) {
  const [items, setItems] = useState(description.items);
  const [ordered, setOrdered] = useState<ResourceItem[]>([]);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [notice, setNotice] = useState<string>();
  const [sequence, setSequence] = useState(1);
  const close = () => setPanel(null);
  const press = useContextPress((item: ResourceItem) => setPanel({ kind: 'menu', item }));
  const item = panel && 'item' in panel ? panel.item : null;

  function save(values: FieldValues, existing?: ResourceItem) {
    const label = textValue(values, 'name', '').trim() || existing?.name || `示例${description.item}`;
    const next = {
      id: existing?.id ?? `example-${sequence}`,
      name: label,
      detail: textValue(values, 'address', existing?.detail ?? '本地'),
      values: { ...values, name: label },
    };
    setItems(existing ? items.map((entry) => entry.id === next.id ? next : entry) : [...items, next]);
    if (!existing) setSequence(sequence + 1);
    close();
    setNotice('已保存 · 示例');
  }

  function move(index: number, by: number) {
    const original = ordered[index];
    const target = ordered[index + by];
    if (!original || !target) return;
    const next = [...ordered];
    next[index] = target;
    next[index + by] = original;
    setOrdered(next);
  }

  return (
    <>
      <PageTitle back={back} actions={
        <IconAction icon={Plus} label={`添加${description.item}`} onClick={() => setPanel({ kind: 'add' })} />
      }>{description.title}</PageTitle>
      <div className="ios-stack">
        <IosGroupedSection>
          {items.map((row) => (
            <div className="ios-tile ios-context-target" key={row.id} {...press(row)}>
              <div className="ios-tile-label">
                <span className="block font-medium">{row.name}</span>
                <span className="ios-detail block">{row.detail}</span>
              </div>
              <IconAction icon={Ellipsis} label={`更多操作，${row.name}`} onClick={() => setPanel({ kind: 'menu', item: row })} />
            </div>
          ))}
          {!items.length && <IosGroupTile label={`暂无${description.item}`} />}
        </IosGroupedSection>
        <IosGroupedSection title="管理">
          {description.sync && <>
            <ActionRow label="全部更新" icon={RefreshCw} onClick={() => setNotice('资源已更新 · 示例')} />
            <ActionRow label="从 URL 导入" onClick={() => setPanel({ kind: 'import-link' })} />
            <ActionRow label="从文件导入" onClick={() => setPanel({ kind: 'import-file' })} />
          </>}
          <ActionRow label="调整顺序" disabled={items.length < 2} onClick={() => { setOrdered(items); setPanel({ kind: 'sort' }); }} />
        </IosGroupedSection>
        {notice && <p className="ios-detail" role="status">{notice}</p>}
      </div>
      {panel?.kind === 'menu' && item && <ActionMenu title={item.name} close={close} options={[
        { label: '查看详情', action: () => setPanel({ kind: 'preview', item }) },
        { label: '编辑', action: () => setPanel({ kind: 'edit', item }) },
        ...(kind === 'groups' ? [{ label: '编辑成员', action: () => setPanel({ kind: 'members', item }) }] : []),
        ...(description.sync ? [{ label: '同步资源', action: () => { setNotice('资源已更新 · 示例'); close(); } }] : []),
        { label: '复制为新项目', action: () => save({ ...item.values, name: `${item.name} 副本` }) },
        { label: '删除', danger: true, action: () => setPanel({ kind: 'remove', item }) },
      ]} />}
      {(panel?.kind === 'add' || panel?.kind === 'edit') && <ResourceEditor key={panel.kind} item={item ?? undefined}
        description={description} close={close} save={(values) => save(values, item ?? undefined)} />}
      {panel?.kind === 'members' && item && <Members item={item} close={close}
        save={(members) => save({ ...item.values, members }, item)} />}
      {panel?.kind === 'preview' && item && (
        <IosSheet title={item.name} onClose={close}>
          <div className="ios-stack">
            <IosGroupedSection>
              <IosGroupTile label="内容" detail={item.detail} />
              <IosGroupTile label="来源" detail={textValue(item.values, 'address', '本地')} />
              {item.values.members && <IosGroupTile label="成员" detail={String(item.values.members)} />}
            </IosGroupedSection>
            {item.values.source && <textarea aria-label="资源预览" rows={9} className="ios-field ui-code" value={String(item.values.source)} readOnly />}
          </div>
        </IosSheet>
      )}
      {panel?.kind === 'remove' && item && <ConfirmSheet title={`删除${description.item}`} action="确认删除" danger close={close}
        confirm={() => { setItems(items.filter(({ id }) => id !== item.id)); close(); }}>删除「{item.name}」？</ConfirmSheet>}
      {panel?.kind === 'sort' && <IosSheet title="调整顺序" onClose={close}>
        <IosGroupedSection>
          {ordered.map((row, index) => (
            <div key={row.id} className="ios-tile">
              <span className="ios-tile-label">{row.name}</span>
              <IconAction icon={ArrowUp} label={`上移${row.name}`} disabled={index === 0} onClick={() => move(index, -1)} />
              <IconAction icon={ArrowDown} label={`下移${row.name}`} disabled={index === ordered.length - 1} onClick={() => move(index, 1)} />
            </div>
          ))}
        </IosGroupedSection>
        <div className="ui-form-actions">
          <Button type="button" variant="plain" onClick={close}>取消</Button>
          <Button type="button" onClick={() => { setItems(ordered); close(); }}>保存</Button>
        </div>
      </IosSheet>}
      {(panel?.kind === 'import-link' || panel?.kind === 'import-file') && <FormSheet title={panel.kind === 'import-link' ? '从 URL 导入' : '从文件导入'}
        close={close} action="导入" groups={[{ title: '来源', fields: [
          field('name', '名称'), panel.kind === 'import-link'
            ? field('address', 'URL', 'https://resource.example/sample.yaml', 'url') : field('source', '示例文件', 'resource-example.yaml'),
        ] }]} save={save} />}
    </>
  );
}

export function ResourcePage({ platform }: { platform: UiPlatform }) {
  const { kind = '', id } = useParams();
  const [params] = useSearchParams();
  const [override, setOverride] = useState<Record<string, FieldValues>>({});
  const from = params.get('from');
  const back = id ? { to: `/profiles/${id}/extend${from === 'home' ? '?from=home' : ''}`, label: '配置扩展' }
    : from === 'custom' ? customBack
      : from === 'advanced' ? { to: '/settings/advanced', label: '进阶配置' }
        : from === 'general' ? { to: '/settings/general', label: '常规' } : resourceBack;
  const resource = resourcePage(kind);
  const form = id && !resource ? settingForm(kind, platform) : undefined;

  if (resource) return <ResourceWorkspace key={`${id ?? 'global'}-${kind}`} kind={kind} description={resource} back={back} />;
  if (form) return <OptionsEditor key={kind} title={form.title} groups={form.groups} back={back}
    initial={override[kind] ?? {}} save={(values) => setOverride({ ...override, [kind]: values })} />;
  return <><PageTitle back={back}>资源</PageTitle><p className="ios-detail">找不到这项资源</p></>;
}
