import { ArrowDown, ArrowUp } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

import type { ByteCount, TrafficSummary } from '../api/generated';
import { Card } from '../components/ui/card';

const units = ['EB', 'PB', 'TB', 'GB', 'MB', 'KB', 'B'];

export function byteLabel(count: ByteCount) {
  const byteCount = BigInt(count);
  for (const [index, unit] of units.entries()) {
    const scale = 1000n ** BigInt(units.length - 1 - index);
    if (byteCount < scale && scale !== 1n) continue;
    const tenths = (byteCount * 10n + scale / 2n) / scale;
    const fraction = tenths % 10n;
    return `${tenths / 10n}${fraction ? `.${fraction}` : ''} ${unit}`;
  }
  return '0 B';
}

function Sparkline({ values, className }: { values: number[]; className: string }) {
  const scale = Math.max(1, ...values);
  const positions = values.map((value, index) => ({
    x: 2 + index * 196 / (values.length - 1),
    y: 28 - 24 * value / scale,
  }));
  let path = '';
  let last: (typeof positions)[number] | undefined;
  for (const point of positions) {
    if (!last) {
      path = `M ${point.x} ${point.y}`;
      last = point;
      continue;
    }
    const midpoint = (last.x + point.x) / 2;
    path += ` C ${midpoint} ${last.y}, ${midpoint} ${point.y}, ${point.x} ${point.y}`;
    last = point;
  }

  return (
    <svg aria-hidden="true" className={className} viewBox="0 0 200 32" preserveAspectRatio="none">
      <path d={path} fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

type TrafficView = { traffic: TrafficSummary; samples: TrafficSummary[] };

const LiveTraffic = memo(function LiveTraffic({ traffic, samples }: TrafficView) {
  return (
    <>
      <dl className="traffic-grid">
        <div className="traffic-lane">
          <dt><ArrowUp aria-hidden="true" className="traffic-up size-4" />上传</dt>
          <dd className="traffic-rate tabular-nums">{byteLabel(traffic.uploadRate)}/s</dd>
        </div>
        <div className="traffic-lane">
          <dt><ArrowDown aria-hidden="true" className="traffic-down size-4" />下载</dt>
          <dd className="traffic-rate tabular-nums">{byteLabel(traffic.downloadRate)}/s</dd>
        </div>
      </dl>
      {samples.length > 1 && (
        <div className="traffic-grid traffic-plots" role="img" aria-label="近期下载与上传速率">
          <Sparkline className="traffic-up" values={samples.map(({ uploadRate }) => Number(uploadRate))} />
          <Sparkline className="traffic-down" values={samples.map(({ downloadRate }) => Number(downloadRate))} />
        </div>
      )}
      <p className="traffic-totals ios-detail tabular-nums">
        <span>本次会话</span>
        <span>↑ {byteLabel(traffic.uploadBytes)}</span>
        <span>↓ {byteLabel(traffic.downloadBytes)}</span>
      </p>
    </>
  );
});

function LiveTrafficCard({ traffic, samples }: TrafficView) {
  const latest = useRef({ traffic, samples });
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [visible, setVisible] = useState(latest.current);

  useEffect(() => {
    latest.current = { traffic, samples };
    if (timer.current !== null) return;
    timer.current = setTimeout(() => {
      timer.current = null;
      setVisible(latest.current);
    }, 250);
  }, [traffic, samples]);

  useEffect(() => () => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
  }, []);

  return <LiveTraffic {...visible} />;
}

export const TrafficCard = memo(function TrafficCard({
  traffic, samples,
}: { traffic: TrafficSummary | null; samples: TrafficSummary[] }) {
  return (
    <section aria-labelledby="traffic-heading">
      <h2 id="traffic-heading" className="ios-section-title">实时流量</h2>
      <Card className="traffic-card">
        {traffic
          ? <LiveTrafficCard traffic={traffic} samples={samples} />
          : <p className="ios-tile ios-detail">连接后显示流量</p>}
      </Card>
    </section>
  );
});
