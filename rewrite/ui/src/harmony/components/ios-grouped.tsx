import { ChevronRight, type LucideIcon } from 'lucide-react';
import { useId, type ReactNode } from 'react';
import { Link } from 'react-router';

import { Card } from './card';
import { cn } from '../../components/ui/classes';

export function IosGroupedSection({
  title, titleIcon: TitleIcon, children, className,
}: { title?: string | undefined; titleIcon?: LucideIcon; children: ReactNode; className?: string }) {
  const heading = useId();
  return (
    <section aria-labelledby={title ? heading : undefined} className={className}>
      {title && <h2 className="ios-section-title" id={heading}>
        {TitleIcon && <TitleIcon className="size-5 shrink-0" aria-hidden="true" />}
        {title}
      </h2>}
      <Card className="ios-list">{children}</Card>
    </section>
  );
}

type TileProps = { label: ReactNode; detail?: ReactNode; icon?: LucideIcon; trailing?: ReactNode };

function TileContent({ label, detail, icon: Icon, trailing }: TileProps) {
  return (
    <>
      {Icon && <span className="ios-icon-tile"><Icon className="size-4" aria-hidden="true" /></span>}
      <span className="ios-tile-label">
        <span className="block font-medium">{label}</span>
        {detail && <span className="ios-detail block">{detail}</span>}
      </span>
      {trailing}
    </>
  );
}

export function IosGroupTile({ className, ...content }: TileProps & { className?: string }) {
  return <div className={cn('ios-tile', className)}><TileContent {...content} /></div>;
}

export function IosGroupLink({ to, className, trailing, ...content }: TileProps & { to: string; className?: string }) {
  return (
    <Link className={cn('ios-tile ios-interactive', className)} to={to}>
      <TileContent {...content} trailing={(
        <span className="ios-tile-end">
          {trailing}
          <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />
        </span>
      )} />
    </Link>
  );
}

export type StatusTone = 'neutral' | 'success' | 'warning' | 'error';

export function StatusDot({ tone = 'neutral' }: { tone?: StatusTone }) {
  return <span className="ios-dot ios-tone" data-tone={tone} aria-hidden="true" />;
}

export function LatencyBadge({ delay }: { delay: number | null }) {
  const hasSample = delay !== null && delay > 0;
  const tone = !hasSample ? 'neutral' : delay > 300 ? 'error' : delay < 120 ? 'success' : 'warning';
  return (
    <span className="ios-badge ios-tone shrink-0 tabular-nums" data-tone={tone}>
      <span className="ios-dot" aria-hidden="true" />
      <span>{hasSample ? `${delay} ms` : '—'}</span>
    </span>
  );
}
