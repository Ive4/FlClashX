import { CircleDot, Globe, ListChecks, Route, type LucideIcon } from 'lucide-react';
import { useId, type ReactNode } from 'react';

import type { Mode } from '../api/generated';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { IosGroupedSection, IosGroupLink } from '../components/ui/ios-grouped';
import './dashboard.css';

export const outboundModes = [
  { value: 'rule', label: '规则', icon: ListChecks },
  { value: 'global', label: '全局', icon: Globe },
  { value: 'direct', label: '直连', icon: CircleDot },
] as const satisfies ReadonlyArray<{ value: Mode; label: string; icon: LucideIcon }>;

type OutboundMode = (typeof outboundModes)[number];

export function OutboundModeCard({ mode, disabled, pending, error, onChange }: {
  mode: Mode;
  disabled?: boolean | undefined;
  pending?: boolean | undefined;
  error?: string | undefined;
  onChange(option: OutboundMode): void;
}) {
  const heading = useId();
  return (
    <section aria-labelledby={heading}>
      <Card className="ui-dashboard-card">
        <h2 id={heading} className="ui-dashboard-heading"><Route aria-hidden="true" />出站</h2>
        <div className="ui-outbound-buttons" role="group" aria-label="出站模式" aria-busy={pending}>
          {outboundModes.map((option) => {
            const Icon = option.icon;
            return (
              <Button key={option.value} variant="plain" aria-pressed={mode === option.value}
                disabled={disabled} onClick={() => onChange(option)}>
                <Icon aria-hidden="true" />{option.label}
              </Button>
            );
          })}
        </div>
        {error && <p className="ios-detail mt-2 text-error" role="alert">{error}</p>}
      </Card>
    </section>
  );
}

export function NetworkOverview({ config, rules, rulesPath }: {
  config: ReactNode;
  rules: ReactNode;
  rulesPath: string;
}) {
  return (
    <IosGroupedSection className="ui-dashboard-section" title="网络概览">
      <IosGroupLink className="overview-link" to="/profiles?from=home" label="生效配置"
        trailing={<span className="ios-detail overview-value">{config}</span>} />
      <IosGroupLink className="overview-link" to={rulesPath} label="应用分流"
        trailing={<span className="ios-detail overview-value">{rules}</span>} />
    </IosGroupedSection>
  );
}

function curvePath(values: number[], peak: number) {
  if (values.length < 2) return '';
  const points = values.map((value, index) => ({
    x: 2 + index * 316 / (values.length - 1),
    y: 70 - 65 * value / peak,
  }));
  return points.map(({ x, y }, index) => {
    const previous = points[index - 1];
    if (!previous) return `M ${x} ${y}`;
    const midpoint = (x + previous.x) / 2;
    return `C ${midpoint} ${previous.y} ${midpoint} ${y} ${x} ${y}`;
  }).join(' ');
}

export function TrafficPlot({ upload, download, label }: {
  upload: number[];
  download: number[];
  label?: string | undefined;
}) {
  const peak = Math.max(1, ...upload, ...download);
  const down = curvePath(download, peak);
  return (
    <svg className="traffic-plot" role={label ? 'img' : undefined} aria-label={label} aria-hidden={!label || undefined}
      viewBox="0 0 320 72" preserveAspectRatio="none">
      <path d="M 2 32 H 318 M 2 53 H 318" className="ui-graph-lines" />
      {down && <path d={`${down} L 318 70 H 2 Z`} className="traffic-area" />}
      <path d={down} className="traffic-down" />
      <path d={curvePath(upload, peak)} className="traffic-up" />
    </svg>
  );
}
