import { ArrowDown, ArrowUp, Activity } from 'lucide-react';
import { memo, useEffect, useId, useRef, useState } from 'react';

import type { ByteCount, TrafficSummary } from '../api/generated';
import { Card } from '../components/ui/card';
import { byteLabel } from '../shell/byte-label';
import { TrafficPlot } from './DashboardCards';

function TrafficRate({ count }: { count: ByteCount }) {
  const [value, unit] = byteLabel(count).split(' ');
  return <dd className="traffic-rate tabular-nums">{value} <span className="traffic-unit">{unit}/s</span></dd>;
}

type TrafficView = { traffic: TrafficSummary; samples: TrafficSummary[] };

const LiveTraffic = memo(function LiveTraffic({ traffic, samples }: TrafficView) {
  return (
    <>
      <dl className="traffic-grid">
        <div className="traffic-lane">
          <dt><ArrowDown aria-hidden="true" className="traffic-down size-4" />下载</dt>
          <TrafficRate count={traffic.downloadRate} />
        </div>
        <div className="traffic-lane">
          <dt><ArrowUp aria-hidden="true" className="traffic-up size-4" />上传</dt>
          <TrafficRate count={traffic.uploadRate} />
        </div>
      </dl>
      <TrafficPlot upload={samples.map(({ uploadRate }) => Number(uploadRate))}
        download={samples.map(({ downloadRate }) => Number(downloadRate))}
        label={samples.length > 1 ? '近期下载与上传速率' : undefined} />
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
  const heading = useId();
  return (
    <section className="dashboard-traffic" aria-labelledby={heading}>
      <Card className="ui-dashboard-card ui-traffic">
        <h2 id={heading} className="ui-dashboard-heading"><Activity aria-hidden="true" />网络流量</h2>
        {traffic
          ? <LiveTrafficCard traffic={traffic} samples={samples} />
          : <p className="ios-detail">连接后显示流量</p>}
      </Card>
    </section>
  );
});
