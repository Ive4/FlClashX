import { ArrowDown, ArrowUp, Plus } from 'lucide-react';
import { useState } from 'react';

import { Button } from '../components/ui/button';
import { IosGroupedSection } from '../components/ui/ios-grouped';
import { IosSheet } from '../components/ui/ios-sheet';

const labels = { traffic: '网络流量', controls: '出站', overview: '网络概览', recent: '最近连接' };
export type DashboardCard = keyof typeof labels;
const defaults: DashboardCard[] = ['traffic', 'controls', 'overview', 'recent'];
const storageKey = 'flclashx.dashboard.cards';

export function readDashboardLayout(): DashboardCard[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(storageKey) ?? 'null');
    if (Array.isArray(value) && new Set(value).size === value.length
      && value.every((card): card is DashboardCard => typeof card === 'string' && Object.hasOwn(labels, card))) {
      return value;
    }
  } catch { /* Storage can be unavailable in a diagnostic viewer. */ }
  return defaults;
}

export function saveDashboardLayout(cards: DashboardCard[]) {
  try {
    localStorage.setItem(storageKey, JSON.stringify(cards));
  } catch { /* The open viewer can still use its layout. */ }
}

export function DashboardLayout({ cards, onSave, onClose }: {
  cards: DashboardCard[];
  onSave(cards: DashboardCard[]): void;
  onClose(): void;
}) {
  const [draft, setDraft] = useState(cards);
  const available = defaults.filter((card) => !draft.includes(card));

  function move(index: number, offset: number) {
    const from = draft[index];
    const to = draft[index + offset];
    if (from === undefined || to === undefined) return;
    const next = [...draft];
    next[index] = to;
    next[index + offset] = from;
    setDraft(next);
  }

  return (
    <IosSheet title="编辑仪表盘" onClose={onClose}>
      <div className="ios-stack">
        <IosGroupedSection title="显示顺序">
          <p className="ios-tile">连接状态固定在顶部</p>
          {draft.map((card, index) => (
            <div key={card} className="ios-tile flex flex-wrap items-center gap-2">
              <span className="flex-1">{labels[card]}</span>
              <Button variant="icon" aria-label={`上移${labels[card]}`} disabled={index === 0} onClick={() => move(index, -1)}>
                <ArrowUp className="size-4" aria-hidden="true" />
              </Button>
              <Button variant="icon" aria-label={`下移${labels[card]}`} disabled={index === draft.length - 1}
                onClick={() => move(index, 1)}><ArrowDown className="size-4" aria-hidden="true" /></Button>
              <Button variant="plain" aria-label={`移除${labels[card]}`}
                onClick={() => setDraft(draft.filter((item) => item !== card))}>移除</Button>
            </div>
          ))}
        </IosGroupedSection>
        {available.length > 0 && <IosGroupedSection title="可添加的组件">
          {available.map((card) => <Button key={card} variant="plain" onClick={() => setDraft([...draft, card])}>
            <Plus className="size-4" aria-hidden="true" />添加{labels[card]}
          </Button>)}
        </IosGroupedSection>}
        <div className="flex flex-wrap justify-between gap-2">
          <Button variant="plain" onClick={() => setDraft(defaults)}>恢复默认</Button>
          <Button onClick={() => onSave(draft)}>完成</Button>
        </div>
      </div>
    </IosSheet>
  );
}
