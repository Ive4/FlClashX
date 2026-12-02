import { useState } from 'react';

import { Button } from '../components/ui/button';
import { IosSheet } from '../components/ui/ios-sheet';
import { Switch } from '../components/ui/switch';

const layouts = { tabs: '页签', expanded: '展开', list: '列表' };
const orders = { configured: '配置顺序', name: '按名称', delay: '按延迟' };
const densities = { standard: '标准', compact: '紧凑' };
const storageKey = 'flclashx.node-display';

export type NodeDisplay = {
  layout: keyof typeof layouts;
  order: keyof typeof orders;
  density: keyof typeof densities;
  icons: boolean;
  hideUnmeasured: boolean;
};
const defaults: NodeDisplay = {
  layout: 'tabs', order: 'configured', density: 'standard', icons: true, hideUnmeasured: false,
};

function choice<T extends string>(options: Record<T, string>, value: string | null, fallback: T): T {
  return Object.keys(options).find((item): item is T => item === value) ?? fallback;
}

export function readNodeDisplay(): NodeDisplay {
  try {
    const saved = new URLSearchParams(localStorage.getItem(storageKey) ?? '');
    return {
      layout: choice(layouts, saved.get('layout'), saved.get('style') === 'list' ? 'list' : defaults.layout),
      order: choice(orders, saved.get('order') ?? saved.get('sort'), defaults.order),
      density: choice(densities, saved.get('density') ?? (saved.get('layout') === 'tight' ? 'compact' : null), defaults.density),
      icons: saved.get('icons') !== 'false' && saved.get('icon') !== 'hidden',
      hideUnmeasured: saved.get('hideUnmeasured') === 'true',
    };
  } catch {
    return defaults;
  }
}

export function saveNodeDisplay(value: NodeDisplay) {
  try {
    localStorage.setItem(storageKey, new URLSearchParams({
      layout: value.layout,
      order: value.order,
      density: value.density,
      icons: String(value.icons),
      hideUnmeasured: String(value.hideUnmeasured),
    }).toString());
  } catch {
    // The current page can still use its display settings.
  }
}

function DisplayChoice<T extends string>({ label, value, options, onChange }: {
  label: string;
  value: T;
  options: Record<T, string>;
  onChange(next: T): void;
}) {
  return (
    <label className="grid gap-1">
      <span className="ios-detail">{label}</span>
      <select className="ios-field w-full" value={value}
        onChange={(event) => onChange(choice(options, event.target.value, value))}>
        {Object.entries(options).map(([id, name]) => <option key={id} value={id}>{String(name)}</option>)}
      </select>
    </label>
  );
}

export function NodeDisplayOptions({ value, onSave, onClose }: {
  value: NodeDisplay;
  onSave(next: NodeDisplay): void;
  onClose(): void;
}) {
  const [draft, setDraft] = useState(value);
  return (
    <IosSheet title="代理显示设置" onClose={onClose}>
      <div className="ios-stack">
        <DisplayChoice label="布局" value={draft.layout} options={layouts}
          onChange={(layout) => setDraft({ ...draft, layout })} />
        <DisplayChoice label="排序" value={draft.order} options={orders}
          onChange={(order) => setDraft({ ...draft, order })} />
        <DisplayChoice label="列表尺寸" value={draft.density} options={densities}
          onChange={(density) => setDraft({ ...draft, density })} />
        <label className="flex min-h-11 items-center justify-between gap-3">
          <span>显示节点图标</span><Switch checked={draft.icons} onCheckedChange={(icons) => setDraft({ ...draft, icons })} />
        </label>
        <label className="flex min-h-11 items-center justify-between gap-3">
          <span>隐藏无测速结果的节点</span>
          <Switch checked={draft.hideUnmeasured} onCheckedChange={(hideUnmeasured) => setDraft({ ...draft, hideUnmeasured })} />
        </label>
        <div className="flex justify-end gap-2">
          <Button variant="plain" onClick={onClose}>取消</Button>
          <Button onClick={() => onSave(draft)}>保存</Button>
        </div>
      </div>
    </IosSheet>
  );
}
